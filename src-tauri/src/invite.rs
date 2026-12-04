//! Kalenderanhänge: Vorschau, Import und Antwort auf Einladungen.
//!
//! Vertrauensgrenze: Die Kalenderdatei stammt aus einer empfangenen
//! Nachricht. Die Oberfläche nennt nur Nachricht und Anhangnummer; den
//! Inhalt holt und liest der Kern (`mailkern::dav::invite`, Grenzen für
//! Größe, Zeilen und Terminzahl). Bei verschlüsselten Nachrichten entsteht
//! der Klartext nur für diesen Vorgang im Arbeitsspeicher.
//! Antworten (Zu-/Absage) baut der Kern: Empfänger ist allein der
//! Organisator aus der Datei; die eigene Adresse muss in der Teilnehmerliste
//! stehen. Die Antwort läuft durch den üblichen Versand (Postausgang,
//! Verschlüsselung und Signatur wie bei jeder Nachricht; eine Antwort auf
//! eine verschlüsselte Einladung geht nur verschlüsselt).
//! Sicherer Fehlerzustand: Erst wird die Antwort vollständig gebaut, dann
//! der Termin gespeichert, dann die Antwort in den Postausgang gelegt.
//! Scheitert ein Schritt, bleibt der vorige folgenlos oder sichtbar.

use std::sync::Arc;

use mailkern::account;
use mailkern::dav::client::CollectionKind;
use mailkern::dav::ical;
use mailkern::dav::invite::{self, Calendar, ImportEvent, Response};
use mailkern::dav::store::{self as dstore, EventMatch};
use mailkern::dav::{self, Outcome};
use mailkern::mime;
use mailkern::openpgp::keystore;
use mailkern::send::{self, CalendarPart, Draft, Protection};
use mailkern::store::{Db, VaultDb};
use serde::Serialize;
use tauri::{AppHandle, State};

use crate::{AppState, CmdResult};

fn kern(e: mailkern::Error) -> String {
    e.to_string()
}

fn db(state: &AppState) -> CmdResult<VaultDb> {
    state
        .vault()
        .and_then(VaultDb::new)
        .ok_or_else(|| tresor::Error::Locked.to_string())
}

/// Ist der Anhang eine Kalenderdatei? (Typ oder Dateiendung)
pub fn is_calendar(name: &str, mime_type: &str) -> bool {
    let m = mime_type.to_ascii_lowercase();
    m == "text/calendar" || m == "application/ics" || name.to_ascii_lowercase().ends_with(".ics")
}

/// Holt und liest den Kalenderanhang Nummer `index` einer Nachricht.
async fn load(
    db: &VaultDb,
    account_id: &str,
    message_id: i64,
    index: usize,
    tz: Option<String>,
) -> CmdResult<Calendar> {
    let opened = crate::mail::open_message(db, account_id, message_id)
        .await?
        .ok_or_else(|| kern(mailkern::Error::MessageTooLarge))??;
    if opened.crypto.decrypt_error.is_some() {
        return Err(kern(mailkern::Error::Decryption));
    }
    let content = opened.content;
    tauri::async_runtime::spawn_blocking(move || {
        // Ortszeit der Oberfläche für die Vorschau, sonst die des Systems.
        let local = tz.map_or_else(ical::system_zone, |t| ical::local_zone(&t));
        let att = mime::attachment(&content, index)?;
        if !is_calendar(&att.name, &att.mime) {
            return Err(mailkern::Error::InvalidInput(
                "Der Anhang ist keine Kalenderdatei.",
            ));
        }
        invite::parse_ics(&att.data, &local)
    })
    .await
    .map_err(|_| "Interner Fehler.".to_owned())?
    .map_err(kern)
}

/// Vorschau eines Termins mit Angaben zu Einladung und vorhandenen Einträgen.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewEvent {
    #[serde(flatten)]
    event: ImportEvent,
    /// Schon in diesen Kalendern (gleiche UID).
    existing: Vec<EventMatch>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    method: Option<String>,
    events: Vec<PreviewEvent>,
    skipped: usize,
    /// Einladung an dieses Konto, die beantwortet werden kann (Adresse).
    invited_as: Option<String>,
    /// Absage des Organisators (`METHOD:CANCEL`).
    cancelled: bool,
    /// Vorgewählter Kalender für Einladungen an dieses Konto.
    invite_calendar: Option<i64>,
}

/// Vorschau einer Kalenderdatei aus einer Nachricht.
#[tauri::command]
pub async fn ics_preview(
    state: State<'_, Arc<AppState>>,
    account_id: String,
    message_id: i64,
    index: usize,
    tz: String,
) -> CmdResult<Preview> {
    let db = db(&state)?;
    let acc = db.run(|c| account::get(c, &account_id)).map_err(kern)?;
    let cal = load(&db, &acc.id, message_id, index, Some(tz)).await?;
    let own = [acc.email.clone()];
    let invited_as = cal
        .events
        .first()
        .and_then(|e| invite::invited_as(&cal, e, &own))
        .map(str::to_owned);
    let events = cal
        .events
        .iter()
        .map(|e| {
            Ok(PreviewEvent {
                existing: db
                    .run(|c| dstore::events_with_uid(c, &e.uid))
                    .map_err(kern)?,
                event: e.clone(),
            })
        })
        .collect::<CmdResult<Vec<_>>>()?;
    Ok(Preview {
        cancelled: cal.method.as_deref() == Some("CANCEL"),
        method: cal.method,
        events,
        skipped: cal.skipped,
        invited_as,
        invite_calendar: db
            .run(|c| dstore::invite_calendar(c, &acc.id))
            .map_err(kern)?,
    })
}

/// Speichert ein Kalenderobjekt in `coll`: Ist ein Termin mit derselben UID
/// dort schon vorhanden, wird er ersetzt, sonst neu angelegt.
async fn store_event(
    state: &AppState,
    db: &VaultDb,
    coll: &dstore::Collection,
    uid: &str,
    object: &str,
) -> CmdResult<Outcome> {
    let existing = db
        .run(|c| dstore::events_with_uid(c, uid))
        .map_err(kern)?
        .into_iter()
        .find(|m| m.collection_id == coll.id);
    match existing {
        Some(m) => {
            let item = db.run(|c| dstore::item(c, m.id)).map_err(kern)?;
            if item.conflict_raw.is_some() {
                return Err(kern(mailkern::Error::InvalidInput(
                    "Für diesen Termin ist ein Konflikt offen. Bitte zuerst im Kalender lösen.",
                )));
            }
            crate::dav::update_in(state, db, &item, object).await
        }
        None => {
            let href_uid = dav::new_uid();
            crate::dav::create_in(state, db, coll, &href_uid, object)
                .await
                .map(|(_, o)| o)
        }
    }
}

fn calendar(db: &VaultDb, id: i64) -> CmdResult<dstore::Collection> {
    let coll = db.run(|c| dstore::collection(c, id)).map_err(kern)?;
    if coll.kind != CollectionKind::Calendar {
        return Err(kern(mailkern::Error::InvalidInput("Kein Kalender")));
    }
    Ok(coll)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportResult {
    imported: usize,
    /// Davon nur vorgemerkt (Server nicht erreichbar).
    queued: usize,
}

/// Übernimmt die ausgewählten Termine (`selected`: Positionen aus der
/// Vorschau) in den Kalender `collection_id`.
#[tauri::command]
pub async fn ics_import(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    account_id: String,
    message_id: i64,
    index: usize,
    collection_id: i64,
    selected: Vec<usize>,
) -> CmdResult<ImportResult> {
    if selected.is_empty() {
        return Err("Kein Termin ausgewählt.".into());
    }
    let db = db(&state)?;
    let coll = calendar(&db, collection_id)?;
    let cal = load(&db, &account_id, message_id, index, None).await?;
    let mut picked: Vec<usize> = selected;
    picked.sort_unstable();
    picked.dedup();
    let mut r = ImportResult {
        imported: 0,
        queued: 0,
    };
    for i in picked {
        let (Some(e), Some(obj)) = (cal.events.get(i), cal.object(i)) else {
            return Err("Termin nicht gefunden.".into());
        };
        let o = store_event(&state, &db, &coll, &e.uid, obj).await?;
        r.imported += 1;
        if o == Outcome::Queued {
            r.queued += 1;
        }
    }
    crate::notify::refresh(&app);
    Ok(r)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RespondResult {
    /// Ergebnis beim Speichern im Kalender (`None` bei Absage).
    stored: Option<Outcome>,
    /// Antwort an den Organisator verschlüsselt.
    encrypted: bool,
}

/// Beantwortet eine Einladung: Antwort an den Organisator in den
/// Postausgang, bei Zusage (auch vorbehaltlich) Termin im Kalender
/// `collection_id` speichern.
#[tauri::command]
pub async fn invite_respond(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    account_id: String,
    message_id: i64,
    index: usize,
    response: Response,
    collection_id: Option<i64>,
) -> CmdResult<RespondResult> {
    let db = db(&state)?;
    let acc = db.run(|c| account::get(c, &account_id)).map_err(kern)?;
    let cal = load(&db, &acc.id, message_id, index, None).await?;
    let (Some(ev), Some(obj)) = (cal.events.first(), cal.object(0)) else {
        return Err("Termin nicht gefunden.".into());
    };
    let own = [acc.email.clone()];
    let me = invite::invited_as(&cal, ev, &own)
        .ok_or("Diese Einladung kann von diesem Konto nicht beantwortet werden.")?
        .to_owned();
    let organizer = ev
        .organizer
        .as_ref()
        .ok_or("Die Einladung nennt keinen Organisator.")?
        .email
        .clone();
    let coll = match (response.stores(), collection_id) {
        (false, _) => None,
        (true, Some(id)) => Some(calendar(&db, id)?),
        (true, None) => return Err("Bitte einen Kalender wählen.".into()),
    };

    // 1. Antwort vollständig bauen (Schutz wie bei jeder Antwort).
    let now = keystore::now();
    let reply = invite::reply(obj, &me, response, now).map_err(kern)?;
    let meta = crate::drafts::reply_meta(&db, &acc.id, message_id)?;
    let keys = db
        .run(|c| {
            send::keyset(
                c,
                &acc.id,
                &send::recipient_emails(std::slice::from_ref(&organizer)),
                now,
            )
        })
        .map_err(kern)?;
    // Verschlüsseln, wenn eigener und Empfängerschlüssel vorhanden sind;
    // Antworten auf verschlüsselte Einladungen nur verschlüsselt.
    let can_encrypt =
        keys.own.encrypt.is_some() && keys.recipients.iter().all(|(_, c)| c.is_some());
    let protection = Protection {
        encrypt: can_encrypt,
        sign: keys.own.signer.is_some(),
    };
    let title = if ev.summary.is_empty() {
        "Termin".to_owned()
    } else {
        ev.summary.clone()
    };
    let verb = match response {
        Response::Accepted => "angenommen",
        Response::Tentative => "vorbehaltlich angenommen",
        Response::Declined => "abgelehnt",
    };
    let d = Draft {
        to: vec![organizer],
        subject: format!("{}: {title}", response.subject_prefix())
            .chars()
            .take(send::MAX_SUBJECT_CHARS)
            .collect::<String>()
            .replace(|c: char| c.is_control(), " "),
        body: format!("{} hat die Einladung „{title}“ {verb}.\n", acc.name),
        in_reply_to: meta.in_reply_to,
        references: meta.references,
        calendar: Some(CalendarPart {
            method: "REPLY",
            data: reply,
        }),
        ..Default::default()
    };
    let acc2 = acc.clone();
    let protected = meta.protected;
    let items = tauri::async_runtime::spawn_blocking(move || {
        send::compose(&acc2, d, protection, protected, &keys)
    })
    .await
    .map_err(|_| "Interner Fehler.".to_owned())?
    .map_err(kern)?;

    // 2. Termin speichern (mit eigenem Teilnahmestatus).
    let stored = match coll {
        Some(coll) => {
            let data = invite::with_partstat(obj, &me, response).map_err(kern)?;
            Some(store_event(&state, &db, &coll, &ev.uid, &data).await?)
        }
        None => None,
    };

    // 3. Antwort in den Postausgang.
    crate::outbox::queue_and_send(&app, &state, &db, acc, &items, None)?;
    crate::notify::refresh(&app);
    Ok(RespondResult {
        stored,
        encrypted: protection.encrypt,
    })
}

/// Kalender, in dem angenommene Einladungen an dieses Mailkonto landen.
#[tauri::command]
pub fn invite_calendar_get(
    state: State<'_, Arc<AppState>>,
    account_id: String,
) -> CmdResult<Option<i64>> {
    db(&state)?
        .run(|c| dstore::invite_calendar(c, &account_id))
        .map_err(kern)
}

#[tauri::command]
pub fn invite_calendar_set(
    state: State<'_, Arc<AppState>>,
    account_id: String,
    collection_id: Option<i64>,
) -> CmdResult<()> {
    db(&state)?
        .run(|c| dstore::set_invite_calendar(c, &account_id, collection_id))
        .map_err(kern)
}

#[cfg(test)]
mod tests {
    use super::is_calendar;

    #[test]
    fn kalenderanhang_erkannt() {
        assert!(is_calendar("einladung.ics", "application/octet-stream"));
        assert!(is_calendar("x", "text/calendar"));
        assert!(is_calendar("x", "application/ics"));
        assert!(!is_calendar("bild.png", "image/png"));
        assert!(!is_calendar("ics.txt", "text/plain"));
    }
}
