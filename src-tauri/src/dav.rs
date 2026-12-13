//! Befehle für Kalender und Kontakte (CalDAV/CardDAV).
//!
//! Vertrauensgrenze: Eingaben aus der Oberfläche werden im Mail-Kern geprüft
//! (Adresse nur `https://`, Texte ohne Steuerzeichen, Zeiträume begrenzt).
//! Einträge werden nur über ihre ID angesprochen; Konto und Zugangsdaten
//! bestimmt der Kern aus der Sammlung des Eintrags.
//! Sicherer Fehlerzustand: Ein DAV-Konto wird erst gespeichert, wenn die
//! Anmeldung gelungen ist und Sammlungen gefunden wurden. Schreibfehler
//! ändern lokal nichts; bei Konflikten bleiben beide Fassungen erhalten.

use std::sync::Arc;

use mailkern::account;
use mailkern::credentials::CredentialKey;
use mailkern::dav::client::{self, DavClient};
use mailkern::dav::ical::{self, ContactInput, EventInput, Timing};
use mailkern::dav::invite;
use mailkern::dav::store::{
    self as dstore, CollectionView, ContactRow, DavAccount, EventOccurrence,
};
use mailkern::dav::{self, DavReport, ItemView, Outcome, subscription};
use mailkern::store::{Db, VaultDb};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State};
use zeroize::Zeroizing;

use crate::{AppState, CmdResult};

/// Ereignis für die Oberfläche nach einem Abgleich.
pub const EVENT_DAV: &str = "dav-abgleich";
const MAX_PASSWORD: usize = 1024;

fn kern(e: mailkern::Error) -> String {
    e.to_string()
}

fn db(state: &AppState) -> CmdResult<VaultDb> {
    state
        .vault()
        .and_then(VaultDb::new)
        .ok_or_else(|| tresor::Error::Locked.to_string())
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Zugang für ein gespeichertes Konto (Passwort aus dem Schlüsselbund).
fn client_for(state: &AppState, acc: &DavAccount) -> CmdResult<DavClient> {
    let base = client::parse_base(&acc.url).map_err(kern)?;
    let password = state
        .creds
        .load(&CredentialKey::dav(&acc.id, &base, &acc.username))
        .map_err(kern)?
        .ok_or_else(|| kern(mailkern::Error::MissingCredentials))?;
    DavClient::new(&state.trust, base, &acc.username, password).map_err(kern)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DavAddResult {
    pub(crate) account: DavAccount,
    collections: usize,
    credentials_persistent: bool,
}

#[tauri::command]
pub fn dav_list_accounts(state: State<'_, Arc<AppState>>) -> CmdResult<Vec<DavAccount>> {
    db(&state)?.run(|c| dstore::list_accounts(c)).map_err(kern)
}

#[tauri::command]
pub async fn dav_add_account(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    name: String,
    url: String,
    username: String,
    password: String,
) -> CmdResult<DavAddResult> {
    dav_add_account_impl(&app, &state, name, url, username, Zeroizing::new(password)).await
}

/// DAV-Konto anlegen (auch für die Konfiguration vom Relay): erst
/// Anmeldung und Sammlungen prüfen, dann speichern.
pub(crate) async fn dav_add_account_impl(
    app: &AppHandle,
    state: &AppState,
    name: String,
    url: String,
    username: String,
    password: Zeroizing<String>,
) -> CmdResult<DavAddResult> {
    if password.is_empty() || password.len() > MAX_PASSWORD {
        return Err("Passwort fehlt oder ist zu lang.".into());
    }
    dstore::validate(&name, &username).map_err(kern)?;
    let base = client::parse_base(&url).map_err(kern)?;
    let db = db(state)?;
    let username = username.trim().to_owned();
    // Erst prüfen (Anmeldung, Sammlungen), dann speichern.
    let probe =
        DavClient::new(&state.trust, base.clone(), &username, password.clone()).map_err(kern)?;
    let found = crate::cancellable(state, probe.discover()).await?;
    let acc = db
        .run(|c| {
            let acc = dstore::create_account(c, &name, base.as_str(), &username)?;
            dstore::replace_collections(c, &acc.id, &found)?;
            Ok(acc)
        })
        .map_err(kern)?;
    if let Err(e) = state
        .creds
        .store(&CredentialKey::dav(&acc.id, &base, &username), &password)
    {
        let _ = db.run(|c| dstore::delete_account(c, &acc.id));
        return Err(kern(e));
    }
    // Erster Abgleich im Hintergrund.
    let (app2, id) = (app.clone(), acc.id.clone());
    tauri::async_runtime::spawn(async move {
        let st = tauri::Manager::state::<Arc<AppState>>(&app2);
        let _ = run_sync(&app2, &st, &id).await;
    });
    Ok(DavAddResult {
        account: acc,
        collections: found.len(),
        credentials_persistent: state.creds.persistent(),
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubscribeResult {
    account: DavAccount,
    events: usize,
    skipped: usize,
}

/// Kalender abonnieren: Adresse prüfen, Datei laden und lesen, dann
/// speichern (nichts wird gespeichert, wenn die Datei kein Kalender ist).
#[tauri::command]
pub async fn dav_subscribe(
    state: State<'_, Arc<AppState>>,
    name: String,
    url: String,
    minutes: u32,
) -> CmdResult<SubscribeResult> {
    subscription::validate_name(&name).map_err(kern)?;
    if !subscription::REFRESH_MINUTES.contains(&minutes) {
        return Err(kern(mailkern::Error::InvalidInput(
            "Aktualisierungs-Takt ist ungültig",
        )));
    }
    let url = subscription::normalize_url(&url).map_err(kern)?;
    let db = db(&state)?;
    let data = crate::cancellable(&state, subscription::fetch(&state.trust, &url)).await?;
    let feed = subscription::split_feed(&data).map_err(kern)?;
    let (account, events) = db
        .run(|c| subscription::store_new(c, &name, &url, minutes, &feed, now()))
        .map_err(kern)?;
    Ok(SubscribeResult {
        account,
        events,
        skipped: feed.skipped,
    })
}

#[tauri::command]
pub fn dav_delete_account(state: State<'_, Arc<AppState>>, id: String) -> CmdResult<()> {
    db(&state)?
        .run(|c| mailkern::autoconfig::ensure_not_managed_dav(c, &id))
        .map_err(kern)?;
    dav_delete_account_impl(&state, &id)
}

/// DAV-Konto löschen (auch beim Ersetzen durch die Relay-Konfiguration).
pub(crate) fn dav_delete_account_impl(state: &AppState, id: &str) -> CmdResult<()> {
    let id = id.to_owned();
    let key = format!("dav:{id}");
    if !state.running.start(&key) {
        return Err(
            "Für dieses Konto läuft gerade ein Abgleich. Bitte gleich erneut versuchen.".into(),
        );
    }
    let r = (|| {
        let db = db(state)?;
        let acc = db.run(|c| dstore::get_account(c, &id)).map_err(kern)?;
        if acc.subscription {
            // Abos haben keine Zugangsdaten im Schlüsselbund.
        } else if let Ok(base) = client::parse_base(&acc.url) {
            state
                .creds
                .remove(&CredentialKey::dav(&acc.id, &base, &acc.username))
                .map_err(kern)?;
        }
        db.run(|c| dstore::delete_account(c, &id)).map_err(kern)
    })();
    state.running.stop(&key);
    r
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct DavEvent {
    account_id: String,
    state: &'static str,
    message: Option<String>,
}

/// Gleicht ein DAV-Konto ab und meldet den Stand an die Oberfläche.
pub(crate) async fn run_sync(app: &AppHandle, state: &AppState, id: &str) -> CmdResult<DavReport> {
    let key = format!("dav:{id}");
    if !state.running.start(&key) {
        return Err("Für dieses Konto läuft bereits ein Abgleich.".into());
    }
    let emit = |s: &'static str, message: Option<String>| {
        let _ = app.emit(
            EVENT_DAV,
            DavEvent {
                account_id: id.to_owned(),
                state: s,
                message,
            },
        );
    };
    emit("running", None);
    let r = async {
        let db = db(state)?;
        let acc = db.run(|c| dstore::get_account(c, id)).map_err(kern)?;
        if acc.subscription {
            // Abo: Datei neu laden und Termine ersetzen (nur lesbar).
            let r = crate::cancellable(state, subscription::refresh(&state.trust, &db, id)).await?;
            return Ok(DavReport {
                collections: 1,
                changed: r.events,
                removed: r.removed,
                ..DavReport::default()
            });
        }
        let client = client_for(state, &acc)?;
        crate::cancellable(state, dav::sync_account(&client, &db, id)).await
    }
    .await;
    state.running.stop(&key);
    crate::notify::refresh(app);
    match &r {
        Ok(_) => emit("done", None),
        Err(e) => emit("error", Some(e.clone())),
    }
    r
}

/// Alle DAV-Konten abgleichen (nach dem Entsperren und regelmäßig).
pub(crate) async fn sync_all(app: &AppHandle, state: &AppState) {
    let Ok(db) = db(state) else { return };
    let Ok(accounts) = db.run(|c| dstore::list_accounts(c)) else {
        return;
    };
    for a in accounts {
        let _ = run_sync(app, state, &a.id).await;
        if state.vault().is_none_or(|v| !v.is_unlocked()) {
            return;
        }
    }
}

#[tauri::command]
pub async fn dav_sync(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    id: String,
) -> CmdResult<DavReport> {
    run_sync(&app, &state, &id).await
}

#[tauri::command]
pub fn dav_list_collections(state: State<'_, Arc<AppState>>) -> CmdResult<Vec<CollectionView>> {
    db(&state)?
        .run(|c| dstore::list_collections(c))
        .map_err(kern)
}

#[tauri::command]
pub fn dav_set_collection_enabled(
    state: State<'_, Arc<AppState>>,
    id: i64,
    enabled: bool,
) -> CmdResult<()> {
    db(&state)?
        .run(|c| dstore::set_enabled(c, id, enabled))
        .map_err(kern)
}

/// Farbe eines Kalenders/Adressbuchs auf diesem Gerät (Palettenschlüssel,
/// `None` = Ausgangswert vom Server bzw. Vorschlag).
#[tauri::command]
pub fn dav_set_collection_color(
    state: State<'_, Arc<AppState>>,
    id: i64,
    color: Option<String>,
) -> CmdResult<()> {
    db(&state)?
        .run(|c| dstore::set_color(c, id, color.as_deref()))
        .map_err(kern)
}

/// Termine im Zeitraum `[from, to)` (Sekunden), Ortszeit nach `tz` (IANA).
#[tauri::command]
pub fn dav_events(
    state: State<'_, Arc<AppState>>,
    from: i64,
    to: i64,
    tz: String,
) -> CmdResult<Vec<EventOccurrence>> {
    let local = ical::local_zone(&tz);
    db(&state)?
        .run(|c| dstore::events_between(c, from, to, &local))
        .map_err(kern)
}

#[tauri::command]
pub fn dav_contacts(state: State<'_, Arc<AppState>>) -> CmdResult<Vec<ContactRow>> {
    db(&state)?.run(|c| dstore::contacts(c)).map_err(kern)
}

#[tauri::command]
pub fn dav_item(state: State<'_, Arc<AppState>>, id: i64, tz: String) -> CmdResult<ItemView> {
    let local = ical::local_zone(&tz);
    let item = db(&state)?.run(|c| dstore::item(c, id)).map_err(kern)?;
    Ok(dav::view(&item, &local))
}

/// Öffnet Link Nummer `number` (ab 1) aus der Notiz eines Termins im
/// Browser des Systems (Bug 30). Die Adresse ermittelt der Kern neu aus dem
/// gespeicherten Termin; die Oberfläche hat sie vorher angezeigt.
#[tauri::command]
pub fn dav_open_link(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    id: i64,
    number: usize,
) -> CmdResult<()> {
    use tauri_plugin_opener::OpenerExt;
    let item = db(&state)?.run(|c| dstore::item(c, id)).map_err(kern)?;
    let links = match dav::view(&item, &ical::local_zone("UTC")) {
        dav::ItemView::Event {
            server: Some(v), ..
        } => v.links,
        _ => Vec::new(),
    };
    let href = number
        .checked_sub(1)
        .and_then(|i| links.get(i))
        .ok_or_else(|| kern(mailkern::Error::NotFound))?;
    if !(href.starts_with("https://") || href.starts_with("http://")) {
        return Err(kern(mailkern::Error::InvalidInput(
            "Nur Web-Adressen werden im Browser geöffnet",
        )));
    }
    app.opener()
        .open_url(href.as_str(), None::<&str>)
        .map_err(|_| "Der Browser konnte nicht geöffnet werden.".to_owned())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EventDto {
    summary: String,
    location: String,
    description: String,
    all_day: bool,
    /// Zeitpunkte (Sekunden) bei Terminen mit Uhrzeit.
    start: i64,
    end: i64,
    /// `YYYY-MM-DD` bei ganztägigen Terminen, Ende inklusiv (wie angezeigt).
    start_date: Option<String>,
    end_date: Option<String>,
    /// Teilnehmeradressen; `None`: unverändert.
    #[serde(default)]
    attendees: Option<Vec<String>>,
    /// Mailkonto für Einladungen bei neuen Terminen (sonst Vorgabe).
    #[serde(default)]
    organizer_account: Option<String>,
    /// Erinnerung (Feature 38); `None`: unverändert.
    #[serde(default)]
    alarm: Option<ical::AlarmChoice>,
    /// Bei wiederkehrenden Terminen Pflicht: ganze Serie oder ein Vorkommen.
    #[serde(default)]
    scope: Option<ScopeDto>,
    /// Wiederholung setzen oder entfernen; fehlt: unverändert.
    #[serde(default)]
    recurrence: Option<RecurrenceDto>,
    /// Zeitzone der Oberfläche (IANA) für Serien und Vorkommen.
    #[serde(default)]
    tz: Option<String>,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "camelCase", tag = "kind", deny_unknown_fields)]
pub enum ScopeDto {
    Series,
    /// Vorkommen mit diesem Beginn (Sekunden, wie im Kalender angezeigt).
    Occurrence {
        start: i64,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind", deny_unknown_fields)]
pub enum RecurrenceDto {
    /// Keine Wiederholung mehr (Ausnahmen entfallen).
    None,
    Set {
        rule: ical::Recurrence,
    },
}

impl RecurrenceDto {
    fn into_change(self) -> Option<ical::Recurrence> {
        match self {
            RecurrenceDto::None => None,
            RecurrenceDto::Set { rule } => Some(rule),
        }
    }
}

/// Neue Fassung eines vorhandenen Termins: einmalige Termine wie bisher,
/// wiederkehrende nur mit ausdrücklichem Umfang (Serie oder Vorkommen).
fn edited_event(
    raw: &str,
    input: &EventInput,
    scope: Option<ScopeDto>,
    recurrence: Option<RecurrenceDto>,
    tz: &str,
) -> CmdResult<String> {
    let local = &ical::local_zone(tz);
    let current = ical::event(raw).map_err(kern)?;
    let change = recurrence.map(RecurrenceDto::into_change);
    if !current.recurring() {
        if matches!(scope, Some(ScopeDto::Occurrence { .. })) {
            return Err(kern(mailkern::Error::InvalidInput(
                "Kein wiederkehrender Termin",
            )));
        }
        let data = ical::update_event(raw, input, now()).map_err(kern)?;
        return match change {
            Some(Some(rule)) => {
                ical::edit_series(&data, input, Some(Some(rule)), local, now()).map_err(kern)
            }
            _ => Ok(data),
        };
    }
    match scope {
        None => Err("Bitte wählen: nur dieser Termin oder die ganze Serie.".into()),
        Some(ScopeDto::Occurrence { start }) => {
            if change.is_some() {
                return Err(kern(mailkern::Error::InvalidInput(
                    "Die Wiederholung gilt nur für die ganze Serie",
                )));
            }
            ical::edit_occurrence(raw, start, input, local, now()).map_err(kern)
        }
        Some(ScopeDto::Series) => ical::edit_series(raw, input, change, local, now()).map_err(kern),
    }
}

impl EventDto {
    fn into_input(self) -> CmdResult<EventInput> {
        let timing = if self.all_day {
            ical::all_day(
                self.start_date.as_deref().unwrap_or(""),
                self.end_date.as_deref().unwrap_or(""),
            )
            .map_err(kern)?
        } else {
            Timing::Timed {
                start: self.start,
                end: self.end,
            }
        };
        Ok(EventInput {
            summary: self.summary,
            location: self.location,
            description: self.description,
            timing,
        })
    }
}

/// Lädt Eintrag samt Zugang (Konto aus der Sammlung des Eintrags).
fn item_and_client(
    state: &AppState,
    db: &VaultDb,
    id: i64,
) -> CmdResult<(dstore::Item, DavClient)> {
    let item = db.run(|c| dstore::item(c, id)).map_err(kern)?;
    let acc = db
        .run(|c| dstore::get_account(c, &item.collection.account_id))
        .map_err(kern)?;
    let client = client_for(state, &acc)?;
    Ok((item, client))
}

/// Zugang zum Server nur für Sammlungen mit Server; lokale Sammlungen
/// (nur auf diesem Gerät) brauchen keinen. Alle Änderungen laufen hier
/// durch; abonnierte Kalender sind nur lesbar.
fn client_if_remote(
    state: &AppState,
    db: &VaultDb,
    coll: &dstore::Collection,
) -> CmdResult<Option<DavClient>> {
    coll.require_writable().map_err(kern)?;
    if coll.local {
        return Ok(None);
    }
    let acc = db
        .run(|c| dstore::get_account(c, &coll.account_id))
        .map_err(kern)?;
    client_for(state, &acc).map(Some)
}

fn collection_of_kind(
    db: &VaultDb,
    id: i64,
    kind: client::CollectionKind,
) -> CmdResult<dstore::Collection> {
    let coll = db.run(|c| dstore::collection(c, id)).map_err(kern)?;
    if coll.kind != kind {
        return Err(kern(mailkern::Error::InvalidInput("Falsche Sammlung")));
    }
    Ok(coll)
}

/// Neuen Eintrag anlegen: lokal sofort, sonst an den Server (vorgemerkt).
pub(crate) async fn create_in(
    state: &AppState,
    db: &VaultDb,
    coll: &dstore::Collection,
    uid: &str,
    data: &str,
) -> CmdResult<(i64, Outcome)> {
    match client_if_remote(state, db, coll)? {
        None => dav::create_local(db, coll, uid, data).map_err(kern),
        Some(client) => crate::cancellable(state, dav::create(&client, db, coll, uid, data)).await,
    }
}

/// Eintrag ändern: lokal sofort, sonst an den Server (vorgemerkt).
pub(crate) async fn update_in(
    state: &AppState,
    db: &VaultDb,
    item: &dstore::Item,
    data: &str,
) -> CmdResult<Outcome> {
    match client_if_remote(state, db, &item.collection)? {
        None => dav::update_local(db, item, data).map_err(kern),
        Some(client) => crate::cancellable(state, dav::update(&client, db, item, data)).await,
    }
}

/// Ergebnis beim Speichern: ID und ob gesendet, zusammengeführt oder
/// vorgemerkt (Server nicht erreichbar).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveResult {
    id: i64,
    outcome: Outcome,
}

/// Termin anlegen (`id` fehlt) oder ändern. Mit Teilnehmern: erst alle
/// Einladungen/Absagen vollständig bauen, dann den Termin speichern, dann
/// die Nachrichten in den Postausgang legen (scheitert ein Schritt, bleibt
/// der vorige folgenlos oder sichtbar).
#[tauri::command]
pub async fn dav_save_event(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    collection_id: i64,
    id: Option<i64>,
    mut event: EventDto,
) -> CmdResult<SaveResult> {
    let mut attendees = event.attendees.take();
    let chosen = event.organizer_account.take();
    let scope = event.scope.take();
    let recurrence = event.recurrence.take();
    let tz = event.tz.take().unwrap_or_default();
    // Teilnehmer gelten für die ganze Serie; ein Vorkommen ändert sie nicht.
    if matches!(scope, Some(ScopeDto::Occurrence { .. })) {
        attendees = None;
    }
    let alarm = event.alarm.take();
    let input = event.into_input()?;
    let db = db(&state)?;
    // Die Erinnerung gilt für die ganze Serie (set_alarm ändert den Haupttermin).
    if alarm.is_some() && matches!(scope, Some(ScopeDto::Occurrence { .. })) {
        return Err(kern(mailkern::Error::InvalidInput(
            "Die Erinnerung gilt für die ganze Serie",
        )));
    }
    match id {
        None => {
            let coll = collection_of_kind(&db, collection_id, client::CollectionKind::Calendar)?;
            coll.require_writable().map_err(kern)?;
            let uid = dav::new_uid();
            let mut data = ical::new_event(&format!("{uid}@secure-mail-client"), &input, now())
                .map_err(kern)?;
            if scope.is_some() {
                return Err(kern(mailkern::Error::InvalidInput(
                    "Neuer Termin hat keine Serie",
                )));
            }
            if let Some(RecurrenceDto::Set { rule }) = recurrence {
                data = ical::edit_series(
                    &data,
                    &input,
                    Some(Some(rule)),
                    &ical::local_zone(&tz),
                    now(),
                )
                .map_err(kern)?;
            }
            if let Some(a) = alarm {
                data = ical::set_alarm(&data, a, now()).map_err(kern)?;
            }
            let mut mails = None;
            if let Some(list) = attendees.filter(|l| !l.is_empty()) {
                let acc = crate::invite::organizer_account(&db, None, chosen.as_deref(), coll.id)?;
                let plan =
                    invite::plan_invites(None, &data, &organizer(&acc), &list).map_err(kern)?;
                mails = Some(
                    crate::invite::build_invites(
                        &db,
                        &acc,
                        &plan.data,
                        &plan.request_to,
                        &plan.data,
                        &[],
                    )
                    .await?,
                );
                data = plan.data;
            }
            let (id, outcome) = create_in(&state, &db, &coll, &uid, &data).await?;
            if let Some(m) = mails {
                crate::invite::queue_invites(&app, &state, &db, m)?;
            }
            Ok(SaveResult { id, outcome })
        }
        Some(id) => {
            let item = db.run(|c| dstore::item(c, id)).map_err(kern)?;
            if item.collection.kind != client::CollectionKind::Calendar {
                return Err(kern(mailkern::Error::InvalidInput("Kein Termin")));
            }
            let mut data = edited_event(&item.raw, &input, scope, recurrence, &tz)?;
            if let Some(a) = alarm {
                data = ical::set_alarm(&data, a, now()).map_err(kern)?;
            }
            let people = invite::people(&item.raw);
            let own: Vec<String> = db
                .run(|c| account::list(c))
                .map_err(kern)?
                .into_iter()
                .map(|a| a.email)
                .collect();
            let org = people.organizer.as_ref().map(|o| o.email.clone());
            let is_own = org
                .as_ref()
                .is_none_or(|o| own.iter().any(|x| dstore::normalize_email(x) == *o));
            // Teilnehmer ändert nur der Organisator; ohne Angabe bleiben sie,
            // Einladungen gehen bei Änderungen trotzdem an alle.
            let list = match attendees {
                Some(l) if !is_own && l.len() != people.attendees.len() => {
                    return Err("Teilnehmer kann nur der Organisator des Termins ändern.".into());
                }
                Some(l) if is_own => Some(l),
                _ if is_own && org.is_some() => {
                    Some(people.attendees.iter().map(|a| a.email.clone()).collect())
                }
                _ => None,
            };
            let mut mails = None;
            if let Some(list) = list
                && (!list.is_empty() || !people.attendees.is_empty())
            {
                let acc = crate::invite::organizer_account(
                    &db,
                    org.as_deref(),
                    chosen.as_deref(),
                    item.collection.id,
                )?;
                let plan = invite::plan_invites(Some(&item.raw), &data, &organizer(&acc), &list)
                    .map_err(kern)?;
                mails = Some(
                    crate::invite::build_invites(
                        &db,
                        &acc,
                        &plan.data,
                        &plan.request_to,
                        &item.raw,
                        &plan.cancel_to,
                    )
                    .await?,
                );
                data = plan.data;
            }
            let outcome = update_in(&state, &db, &item, &data).await?;
            if let Some(m) = mails {
                crate::invite::queue_invites(&app, &state, &db, m)?;
            }
            Ok(SaveResult { id, outcome })
        }
    }
}

fn organizer(acc: &account::Account) -> invite::Organizer {
    invite::Organizer {
        email: acc.email.clone(),
        name: acc.name.clone(),
    }
}

/// Kontakt anlegen (`id` fehlt) oder ändern.
#[tauri::command]
pub async fn dav_save_contact(
    state: State<'_, Arc<AppState>>,
    collection_id: i64,
    id: Option<i64>,
    mut contact: ContactInput,
) -> CmdResult<SaveResult> {
    let db = db(&state)?;
    // Schlüssel aus dem Schlüsselbund: öffentliche Daten setzt der Kern ein.
    for k in contact.keys.iter_mut().flatten() {
        if let Some(fp) = &k.fingerprint {
            k.data = Some(
                db.run(|c| mailkern::openpgp::keystore::export_public_binary(c, fp))
                    .map_err(kern)?,
            );
        }
    }
    match id {
        None => {
            let coll = collection_of_kind(&db, collection_id, client::CollectionKind::Addressbook)?;
            let uid = dav::new_uid();
            let data = ical::new_contact(&uid, &contact, now()).map_err(kern)?;
            let (id, outcome) = create_in(&state, &db, &coll, &uid, &data).await?;
            Ok(SaveResult { id, outcome })
        }
        Some(id) => {
            let item = db.run(|c| dstore::item(c, id)).map_err(kern)?;
            if item.collection.kind != client::CollectionKind::Addressbook {
                return Err(kern(mailkern::Error::InvalidInput("Kein Kontakt")));
            }
            let data = ical::update_contact(&item.raw, &contact, now()).map_err(kern)?;
            let outcome = update_in(&state, &db, &item, &data).await?;
            Ok(SaveResult { id, outcome })
        }
    }
}

/// Öffentlichen Schlüssel aus einem Kontakt in den Schlüsselbund übernehmen
/// (nur auf ausdrücklichen Wunsch; private Teile werden abgelehnt).
#[tauri::command]
pub fn dav_contact_key_import(
    state: State<'_, Arc<AppState>>,
    id: i64,
    index: usize,
) -> CmdResult<crate::keys::ImportOutcome> {
    let db = db(&state)?;
    let item = db.run(|c| dstore::item(c, id)).map_err(kern)?;
    if item.collection.kind != client::CollectionKind::Addressbook {
        return Err(kern(mailkern::Error::InvalidInput("Kein Kontakt")));
    }
    let key = dav::contact_public_key(&item.raw, index).map_err(kern)?;
    crate::keys::run_import(&state, Zeroizing::new(key), None, None)
}

/// Eintrag löschen. Eigene Termine mit Teilnehmern: Absage an alle
/// (erst gebaut, nach dem Löschen in den Postausgang).
#[tauri::command]
pub async fn dav_delete_item(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    id: i64,
) -> CmdResult<Outcome> {
    let db = db(&state)?;
    let item = db.run(|c| dstore::item(c, id)).map_err(kern)?;
    let mut mails = None;
    if item.collection.kind == client::CollectionKind::Calendar
        && item.collection.require_writable().is_ok()
    {
        let own: Vec<String> = db
            .run(|c| account::list(c))
            .map_err(kern)?
            .into_iter()
            .map(|a| a.email)
            .collect();
        if let Some(org) = invite::own_organizer(&item.raw, &own) {
            let acc = crate::invite::organizer_account(&db, Some(&org), None, item.collection.id)?;
            let to: Vec<String> = invite::people(&item.raw)
                .attendees
                .into_iter()
                .map(|a| a.email)
                .collect();
            mails = Some(
                crate::invite::build_invites(&db, &acc, &item.raw, &[], &item.raw, &to).await?,
            );
        }
    }
    let outcome = match client_if_remote(&state, &db, &item.collection)? {
        None => dav::delete_local(&db, &item).map_err(kern)?,
        Some(client) => crate::cancellable(&state, dav::delete(&client, &db, &item)).await?,
    };
    if let Some(m) = mails {
        crate::invite::queue_invites(&app, &state, &db, m)?;
    }
    Ok(outcome)
}

/// Nur ein Vorkommen einer Serie löschen (#159): `EXDATE` im Termin, dann
/// wie jede Änderung lokal sofort bzw. mit `If-Match` an den Server
/// (vorgemerkt). Als Organisator mit Teilnehmern geht die geänderte Serie
/// an alle (wie beim Bearbeiten eines Vorkommens).
#[tauri::command]
pub async fn dav_delete_occurrence(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    id: i64,
    start: i64,
    tz: Option<String>,
) -> CmdResult<Outcome> {
    let db = db(&state)?;
    let item = db.run(|c| dstore::item(c, id)).map_err(kern)?;
    if item.collection.kind != client::CollectionKind::Calendar {
        return Err(kern(mailkern::Error::InvalidInput("Kein Termin")));
    }
    item.collection.require_writable().map_err(kern)?;
    let local = ical::local_zone(tz.as_deref().unwrap_or_default());
    let mut data = ical::delete_occurrence(&item.raw, start, &local, now()).map_err(kern)?;
    let people = invite::people(&item.raw);
    let own: Vec<String> = db
        .run(|c| account::list(c))
        .map_err(kern)?
        .into_iter()
        .map(|a| a.email)
        .collect();
    let org = people.organizer.as_ref().map(|o| o.email.clone());
    let is_own = org
        .as_ref()
        .is_some_and(|o| own.iter().any(|x| dstore::normalize_email(x) == *o));
    let mut mails = None;
    if is_own && !people.attendees.is_empty() {
        let list: Vec<String> = people.attendees.iter().map(|a| a.email.clone()).collect();
        let acc = crate::invite::organizer_account(&db, org.as_deref(), None, item.collection.id)?;
        let plan =
            invite::plan_invites(Some(&item.raw), &data, &organizer(&acc), &list).map_err(kern)?;
        mails = Some(
            crate::invite::build_invites(
                &db,
                &acc,
                &plan.data,
                &plan.request_to,
                &item.raw,
                &plan.cancel_to,
            )
            .await?,
        );
        data = plan.data;
    }
    let outcome = update_in(&state, &db, &item, &data).await?;
    if let Some(m) = mails {
        crate::invite::queue_invites(&app, &state, &db, m)?;
    }
    Ok(outcome)
}

/// Konflikt lösen: eigene Fassung übernehmen (`keep_mine`) oder verwerfen.
#[tauri::command]
pub async fn dav_resolve_conflict(
    state: State<'_, Arc<AppState>>,
    id: i64,
    keep_mine: bool,
) -> CmdResult<Outcome> {
    let db = db(&state)?;
    let (item, client) = item_and_client(&state, &db, id)?;
    crate::cancellable(&state, dav::resolve(&client, &db, &item, keep_mine)).await
}

/// Abgleich-Takt eines DAV-Kontos (1, 5, 10, 30 oder 60 Minuten).
#[tauri::command]
pub fn dav_set_sync_interval(
    state: State<'_, Arc<AppState>>,
    id: String,
    minutes: u32,
) -> CmdResult<()> {
    db(&state)?
        .run(|c| dstore::set_sync_minutes(c, &id, minutes))
        .map_err(kern)
}

/// Offene lokale Änderung verwerfen (Serverfassung gilt wieder).
#[tauri::command]
pub fn dav_discard_pending(state: State<'_, Arc<AppState>>, id: i64) -> CmdResult<()> {
    let db = db(&state)?;
    let item = db.run(|c| dstore::item(c, id)).map_err(kern)?;
    db.run(|c| dstore::discard_pending(c, &item)).map_err(kern)
}

/// Ob Kalender und Adressbuch nur auf diesem Gerät eingeschaltet sind.
#[tauri::command]
pub fn dav_local_get(state: State<'_, Arc<AppState>>) -> CmdResult<bool> {
    db(&state)?.run(|c| dstore::local_active(c)).map_err(kern)
}

/// Kalender und Adressbuch nur auf diesem Gerät ein- oder ausschalten.
/// Ausschalten blendet sie aus; die Daten bleiben im Tresor.
#[tauri::command]
pub fn dav_local_set(app: AppHandle, state: State<'_, Arc<AppState>>, on: bool) -> CmdResult<()> {
    db(&state)?
        .run(|c| dstore::set_local(c, on))
        .map_err(kern)?;
    crate::notify::refresh(&app);
    Ok(())
}

/// Kontakte mit dieser E-Mail-Adresse (Dublettenprüfung).
#[tauri::command]
pub fn dav_contacts_with_email(
    state: State<'_, Arc<AppState>>,
    email: String,
) -> CmdResult<Vec<dstore::ContactMatch>> {
    db(&state)?
        .run(|c| dstore::contacts_with_email(c, &email))
        .map_err(kern)
}

/// Adressvorschläge aus den Kontakten für das Schreibfenster.
#[tauri::command]
pub fn suggest_addresses(
    state: State<'_, Arc<AppState>>,
    query: String,
) -> CmdResult<Vec<dstore::AddressSuggestion>> {
    db(&state)?
        .run(|c| dstore::suggest_addresses(c, &query))
        .map_err(kern)
}

/// Fällige DAV-Konten nach ihrem Takt abgleichen. Offene lokale Änderungen
/// werden spätestens nach einer Minute erneut gesendet. Fehlversuche
/// zählen wie ein Abgleich, damit ein nicht erreichbarer Server nicht
/// ständig angefragt wird.
pub(crate) async fn sync_due(
    app: &AppHandle,
    state: &AppState,
    attempts: &mut std::collections::HashMap<String, i64>,
) {
    let Ok(db) = db(state) else { return };
    let Ok(accounts) = db.run(|c| dstore::list_accounts(c)) else {
        return;
    };
    attempts.retain(|id, _| accounts.iter().any(|a| &a.id == id));
    let t = now();
    for a in accounts {
        let pending = db.run(|c| dstore::pending_count(c, &a.id)).unwrap_or(0) > 0;
        let attempt = attempts.get(&a.id).copied();
        if !crate::is_due(t, a.last_sync, attempt, a.sync_minutes, pending) {
            continue;
        }
        attempts.insert(a.id.clone(), t);
        let _ = run_sync(app, state, &a.id).await;
        if state.vault().is_none_or(|v| !v.is_unlocked()) {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::is_due;

    #[test]
    fn faelligkeit_nach_takt() {
        let t = 10_000;
        // Noch nie abgeglichen: sofort.
        assert!(is_due(t, None, None, 10, false));
        // Takt 1 Minute.
        assert!(!is_due(t, Some(t - 59), None, 1, false));
        assert!(is_due(t, Some(t - 60), None, 1, false));
        // Takt 60 Minuten.
        assert!(!is_due(t, Some(t - 3599), None, 60, false));
        assert!(is_due(t, Some(t - 3600), None, 60, false));
        // Fehlversuch zählt wie ein Abgleich (kein Dauerfeuer).
        assert!(!is_due(t, Some(t - 7200), Some(t - 30), 30, false));
        // Offene Änderungen: spätestens nach einer Minute erneut.
        assert!(is_due(t, Some(t - 61), Some(t - 61), 60, true));
        assert!(!is_due(t, Some(t - 30), None, 60, true));
    }
}
