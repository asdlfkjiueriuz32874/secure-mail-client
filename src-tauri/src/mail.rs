//! Befehle für Abgleich und Lesen.
//!
//! Vertrauensgrenze: Nachrichteninhalte sind fremde Eingabe. Die Oberfläche
//! erhält nur bereinigten reinen Text; HTML wird nie als HTML ausgeliefert.
//! Kontotrennung: Jeder Befehl nennt das Konto; Objekte anderer Konten sind
//! nicht erreichbar.
//! Sicherer Fehlerzustand: Eine Sperre bricht den Abgleich ab; danach schreibt
//! die alte Sitzung nichts mehr.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use mailkern::account;
use mailkern::credentials::{CredentialKey, Service};
use mailkern::imap;
use mailkern::mime::View;
use mailkern::openpgp::keystore;
use mailkern::openpgp::pgpmime::{self, Crypto, Opened};
use mailkern::remove::{self, Outcome};
use mailkern::store::{self, Db, FolderView, MessageRow, VaultDb};
use mailkern::sync::{self, Report};
use serde::Serialize;
use tauri::{AppHandle, Emitter, State};
use zeroize::Zeroizing;

use crate::{AppState, CmdResult};

/// Ereignis an die Oberfläche: Stand eines Abgleichs.
pub const EVENT_SYNC: &str = "abgleich";

/// Nach eigenen Aktionen (Senden, Löschen, Ordnerwechsel) frühestens so
/// lange nach dem letzten Abgleich erneut abgleichen.
pub const ACTION_SYNC_GAP: i64 = 20;

/// Konten, die gerade abgeglichen werden (kein doppelter Lauf).
#[derive(Default)]
pub(crate) struct Running(Mutex<HashSet<String>>);

impl Running {
    pub(crate) fn start(&self, id: &str) -> bool {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id.to_owned())
    }
    pub(crate) fn stop(&self, id: &str) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
    }
    /// Wartet höchstens `limit`, bis das Konto frei ist. Nutzeraktionen
    /// (Verschieben, Markieren, Regeln …) sollen nicht scheitern, nur weil
    /// gerade die Gelesen-Markierung oder ein Abgleich läuft.
    pub(crate) async fn acquire(&self, id: &str, limit: std::time::Duration) -> bool {
        let deadline = tokio::time::Instant::now() + limit;
        loop {
            if self.start(id) {
                return true;
            }
            if tokio::time::Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    }
}

/// Höchste Wartezeit einer Nutzeraktion auf laufende Arbeit am Konto.
const ACTION_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct SyncEvent {
    account_id: String,
    state: &'static str,
    message: Option<String>,
    report: Option<Report>,
}

fn kern(e: mailkern::Error) -> String {
    e.to_string()
}

fn db(state: &AppState) -> CmdResult<VaultDb> {
    state
        .vault()
        .and_then(VaultDb::new)
        .ok_or_else(|| tresor::Error::Locked.to_string())
}

/// Gleicht ein Konto ab und meldet den Stand an die Oberfläche.
pub(crate) async fn run_sync(
    app: &AppHandle,
    state: &AppState,
    account_id: &str,
) -> CmdResult<Report> {
    run_sync_scoped(app, state, account_id, None).await
}

/// Was nach einer Aktion abgeglichen wird (#145).
pub(crate) enum Resync {
    /// Nichts (z. B. Suche auf dem Server, Prüfung).
    None,
    /// Das ganze Konto (Ordnerliste hat sich geändert, Ziele unbekannt).
    Account,
    /// Nur diese Ordner.
    Folders(Vec<i64>),
}

/// Ordner, die nach Aktionen auf den Abgleich warten (je Konto), damit
/// mehrere Aktionen kurz hintereinander einen Abgleich teilen.
static PENDING_FOLDERS: Mutex<Vec<(String, Vec<i64>)>> = Mutex::new(Vec::new());
/// Wartezeit, bevor nach einer Aktion die betroffenen Ordner abgeglichen
/// werden (sammelt schnelle Folgeaktionen).
const FOLDER_SYNC_DELAY: std::time::Duration = std::time::Duration::from_secs(2);

fn after_action(app: &AppHandle, account_id: &str, resync: Resync) {
    match resync {
        Resync::None => {}
        Resync::Account => sync_soon(app, account_id),
        Resync::Folders(f) => sync_folders_soon(app, account_id, f),
    }
}

/// Merkt Ordner zum Abgleich vor (ohne Doppelte). `true`: erster Eintrag
/// des Kontos, der Abgleich muss geplant werden.
fn queue_folders(
    pending: &mut Vec<(String, Vec<i64>)>,
    account_id: &str,
    folders: Vec<i64>,
) -> bool {
    match pending.iter_mut().find(|(a, _)| a == account_id) {
        Some((_, f)) => {
            for id in folders {
                if !f.contains(&id) {
                    f.push(id);
                }
            }
            false
        }
        None => {
            let mut f: Vec<i64> = Vec::new();
            for id in folders {
                if !f.contains(&id) {
                    f.push(id);
                }
            }
            pending.push((account_id.to_owned(), f));
            true
        }
    }
}

/// Nach einer Aktion nur die betroffenen Ordner abgleichen (#145): statt
/// des ganzen Kontos, gesammelt für 2 s.
pub(crate) fn sync_folders_soon(app: &AppHandle, account_id: &str, folders: Vec<i64>) {
    if folders.is_empty() {
        return;
    }
    let first = queue_folders(
        &mut PENDING_FOLDERS.lock().unwrap_or_else(|e| e.into_inner()),
        account_id,
        folders,
    );
    if !first {
        return;
    }
    let (app, id) = (app.clone(), account_id.to_owned());
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(FOLDER_SYNC_DELAY).await;
        let folders = {
            let mut p = PENDING_FOLDERS.lock().unwrap_or_else(|e| e.into_inner());
            let i = p.iter().position(|(a, _)| *a == id);
            i.map(|i| p.remove(i).1).unwrap_or_default()
        };
        let state = tauri::Manager::state::<Arc<AppState>>(&app);
        if state.vault().is_none_or(|v| !v.is_unlocked()) {
            return;
        }
        // Läuft gerade ein Abgleich des Kontos, erfasst er die Änderungen.
        let _ = run_sync_scoped(&app, &state, &id, Some(&folders)).await;
    });
}

/// Abgleich eines Kontos; mit `only` nur dieses Ordners (Feature 39,
/// „Ordner abgleichen“). Ein einzelner Ordner zählt nicht als vollständiger
/// Abgleich (Zeitpunkt „zuletzt abgeglichen“ bleibt).
pub(crate) async fn run_sync_scoped(
    app: &AppHandle,
    state: &AppState,
    account_id: &str,
    only: Option<&[i64]>,
) -> CmdResult<Report> {
    if !state.running.start(account_id) {
        return Err("Für dieses Konto läuft bereits ein Abgleich.".into());
    }
    let emit = |s: &'static str, message: Option<String>, report: Option<Report>| {
        let _ = app.emit(
            EVENT_SYNC,
            SyncEvent {
                account_id: account_id.to_owned(),
                state: s,
                message,
                report,
            },
        );
    };
    emit("running", None, None);
    let result: CmdResult<Report> = async {
        let db = db(state)?;
        let acc = db.run(|c| account::get(c, account_id)).map_err(kern)?;
        let password = state
            .creds
            .load(&CredentialKey::new(&acc, Service::Imap))
            .map_err(kern)?
            .ok_or_else(|| kern(mailkern::Error::MissingCredentials))?;
        let mark = db.run(|c| store::inbox_mark(c, account_id)).ok().flatten();
        let report = crate::cancellable(state, async {
            let mut s = imap::connect(&acc.imap, &acc.username, &password, &state.trust).await?;
            let r = match only {
                None => sync::sync_account(&mut s, &acc.id, &db).await,
                Some(folders) => {
                    let mut total = Report::default();
                    let mut res = Ok(());
                    for &folder in folders {
                        match sync::sync_single_folder(&mut s, &acc.id, folder, &db).await {
                            Ok(r) => {
                                total.folders += r.folders;
                                total.new_messages += r.new_messages;
                                total.removed += r.removed;
                                total.reset_folders += r.reset_folders;
                                total.flags_sent += r.flags_sent;
                                total.flag_changes += r.flag_changes;
                            }
                            // Ordner inzwischen gelöscht: überspringen.
                            Err(mailkern::Error::NotFound) => {}
                            Err(e) => {
                                res = Err(e);
                                break;
                            }
                        }
                    }
                    res.map(|()| total)
                }
            };
            // Regeln für neue Nachrichten im Posteingang (nicht beim ersten
            // Abgleich). Fehler stehen im Regelprotokoll, der Abgleich gilt.
            if r.is_ok()
                && let Some(mark) = mark
            {
                let _ = mailkern::rules::run_new(&db, &mut s, &acc.id, mark).await;
            }
            let _ = s.logout().await;
            r
        })
        .await?;
        // Antworten auf eigene Einladungen übernehmen (nicht beim ersten
        // Abgleich eines Kontos).
        if let Some(mark) = mark
            && crate::invite::process_replies(state, account_id, mark).await > 0
        {
            crate::notify::refresh(app);
        }
        // Neue ungelesene Nachrichten im Posteingang melden (nicht beim
        // ersten Abgleich eines Kontos).
        if let Some(mark) = mark
            && let Ok((total, list)) = db.run(|c| store::new_inbox_messages(c, account_id, mark, 3))
        {
            crate::notify::new_mail(app, db.session(), &acc.name, total, &list);
        }
        if only.is_none() {
            let _ = db.run(|c| account::set_last_sync(c, account_id, now()));
        }
        Ok(report)
    }
    .await;
    state.running.stop(account_id);
    match &result {
        Ok(r) => emit("done", None, Some(r.clone())),
        Err(e) => emit("error", Some(e.clone()), None),
    }
    result
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Ein Konto vollständig: Abgleich (inkl. vorgemerkter Gelesen-Markierungen),
/// Postausgang senden, Suchindex nachholen.
pub(crate) async fn sync_one(app: &AppHandle, state: &AppState, account_id: &str) {
    let _ = run_sync(app, state, account_id).await;
    // Wartende Nachrichten senden, fehlende Kopien nachholen.
    let _ = crate::outbox::process(app, state, account_id).await;
    // Suchindex für ältere Nachrichten schrittweise nachholen.
    if let Ok(db) = db(state) {
        let _ = tauri::async_runtime::spawn_blocking(move || catch_up(&db, 25)).await;
    }
    // Entschlüsselte Kopien für die Suche (nur wenn eingeschaltet).
    crate::crypto::index_encrypted(state).await;
}

/// Gleicht alle Konten ab (nach dem Entsperren).
pub(crate) async fn sync_all(app: &AppHandle, state: &AppState) {
    let Ok(db) = db(state) else { return };
    let Ok(accounts) = db.run(|c| account::list(c)) else {
        return;
    };
    for a in accounts {
        // Fehler einzelner Konten melden, die anderen trotzdem abgleichen.
        sync_one(app, state, &a.id).await;
        if state.vault().is_none_or(|v| !v.is_unlocked()) {
            return;
        }
    }
}

/// Fällige Konten nach ihrem Takt abgleichen. Vorgemerkte Gelesen-
/// Markierungen und wartende Nachrichten spätestens nach 60 s erneut.
pub(crate) async fn sync_due(
    app: &AppHandle,
    state: &AppState,
    attempts: &mut std::collections::HashMap<String, i64>,
) {
    let Ok(db) = db(state) else { return };
    let Ok(infos) = db.run(|c| account::sync_info(c)) else {
        return;
    };
    attempts.retain(|id, _| infos.iter().any(|a| &a.account_id == id));
    let t = now();
    for a in infos {
        let pending = db
            .run(|c| {
                Ok(
                    !store::folders_with_pending_seen(c, &a.account_id)?.is_empty()
                        || !mailkern::send::queued(c, &a.account_id)?.is_empty(),
                )
            })
            .unwrap_or(false);
        let attempt = attempts.get(&a.account_id).copied();
        if !crate::is_due(t, a.last_sync, attempt, a.sync_minutes, pending) {
            continue;
        }
        attempts.insert(a.account_id.clone(), t);
        sync_one(app, state, &a.account_id).await;
        if state.vault().is_none_or(|v| !v.is_unlocked()) {
            return;
        }
    }
}

/// Nach einer eigenen Aktion im Hintergrund abgleichen (Senden, Löschen,
/// Wechsel in Gesendet/Papierkorb/Postausgang), nicht öfter als alle 20 s.
pub(crate) fn sync_soon(app: &AppHandle, account_id: &str) {
    let (app, id) = (app.clone(), account_id.to_owned());
    tauri::async_runtime::spawn(async move {
        let state = tauri::Manager::state::<Arc<AppState>>(&app);
        let Ok(db) = db(&state) else { return };
        let last = db
            .run(|c| account::sync_info(c))
            .ok()
            .and_then(|v| v.into_iter().find(|i| i.account_id == id))
            .and_then(|i| i.last_sync);
        if last.is_some_and(|l| now() - l < ACTION_SYNC_GAP) {
            return;
        }
        sync_one(&app, &state, &id).await;
    });
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MarkResult {
    /// War ungelesen und ist jetzt lokal gelesen.
    changed: bool,
}

/// Nachricht als gelesen markieren: lokal sofort, auf dem Server über
/// den Abgleich (vorgemerkt, auch ohne Netz). Sendet sofort im Hintergrund.
#[tauri::command]
pub fn mark_read(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    account_id: String,
    message_id: i64,
) -> CmdResult<MarkResult> {
    let db = db(&state)?;
    let changed = db
        .run(|c| store::mark_seen(c, &account_id, message_id))
        .map_err(kern)?;
    if changed {
        let (app, id) = (app.clone(), account_id.clone());
        tauri::async_runtime::spawn(async move {
            let st = tauri::Manager::state::<Arc<AppState>>(&app);
            let _ = push_flags(&st, &id).await;
        });
    }
    Ok(MarkResult { changed })
}

/// Sendet nur die vorgemerkten Gelesen-Markierungen (ohne vollen Abgleich).
async fn push_flags(state: &AppState, account_id: &str) -> CmdResult<()> {
    if !state.running.start(account_id) {
        return Ok(()); // der laufende Abgleich nimmt sie mit
    }
    let r = async {
        let db = db(state)?;
        let acc = db.run(|c| account::get(c, account_id)).map_err(kern)?;
        let password = state
            .creds
            .load(&CredentialKey::new(&acc, Service::Imap))
            .map_err(kern)?
            .ok_or_else(|| kern(mailkern::Error::MissingCredentials))?;
        crate::cancellable(state, async {
            let mut s = imap::connect(&acc.imap, &acc.username, &password, &state.trust).await?;
            let r = sync::push_seen(&mut s, &acc.id, &db).await;
            let _ = s.logout().await;
            r
        })
        .await
        .map(|_| ())
    }
    .await;
    state.running.stop(account_id);
    r
}

/// Abgleich-Takt und letzter Abgleich aller Mailkonten.
#[tauri::command]
pub fn mail_sync_info(state: State<'_, Arc<AppState>>) -> CmdResult<Vec<account::SyncInfo>> {
    db(&state)?.run(|c| account::sync_info(c)).map_err(kern)
}

/// Abgleich-Takt eines Mailkontos (1, 5, 10, 30 oder 60 Minuten).
#[tauri::command]
pub fn set_mail_sync_interval(
    state: State<'_, Arc<AppState>>,
    account_id: String,
    minutes: u32,
) -> CmdResult<()> {
    db(&state)?
        .run(|c| account::set_sync_minutes(c, &account_id, minutes))
        .map_err(kern)
}

/// Nach einem Ordnerwechsel (Gesendet, Papierkorb, Postausgang): bald abgleichen.
#[tauri::command]
pub fn sync_soon_cmd(app: AppHandle, account_id: String) {
    sync_soon(&app, &account_id);
}

#[tauri::command]
pub async fn sync_account(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    account_id: String,
) -> CmdResult<Report> {
    let r = run_sync(&app, &state, &account_id).await;
    // Danach wartende Nachrichten senden (auch nach Passworteingabe).
    let app2 = app.clone();
    tauri::async_runtime::spawn(async move {
        let st = tauri::Manager::state::<Arc<AppState>>(&app2);
        let _ = crate::outbox::process(&app2, &st, &account_id).await;
    });
    r
}

/// Nur einen Ordner abgleichen (Kontextmenü, Feature 39).
#[tauri::command]
pub async fn sync_folder(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    account_id: String,
    folder_id: i64,
) -> CmdResult<Report> {
    run_sync_scoped(&app, &state, &account_id, Some(&[folder_id])).await
}

/// Posteingänge aller Konten (Feature 39).
#[tauri::command]
pub fn list_unified_inbox(
    state: State<'_, Arc<AppState>>,
    offset: u32,
    limit: u32,
) -> CmdResult<Vec<store::UnifiedRow>> {
    db(&state)?
        .run(|c| store::list_unified_inbox(c, offset, limit))
        .map_err(kern)
}

/// Alle Nachrichten eines Ordners als gelesen markieren: lokal sofort,
/// Server über die vorgemerkten Markierungen (Feature 39).
#[tauri::command]
pub fn mark_folder_read(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    account_id: String,
    folder_id: i64,
) -> CmdResult<usize> {
    let db = db(&state)?;
    let n = db
        .run(|c| store::mark_folder_seen(c, &account_id, folder_id))
        .map_err(kern)?;
    if n > 0 {
        let (app, id) = (app.clone(), account_id.clone());
        tauri::async_runtime::spawn(async move {
            let st = tauri::Manager::state::<Arc<AppState>>(&app);
            let _ = push_flags(&st, &id).await;
        });
    }
    Ok(n)
}

/// Favoriten-Ordner (Feature 39).
#[tauri::command]
pub fn favorites_get(
    state: State<'_, Arc<AppState>>,
) -> CmdResult<Vec<mailkern::favorites::Favorite>> {
    db(&state)?
        .run(|c| mailkern::favorites::list(c))
        .map_err(kern)
}

#[tauri::command]
pub fn favorites_set(
    state: State<'_, Arc<AppState>>,
    favorites: Vec<mailkern::favorites::Favorite>,
) -> CmdResult<Vec<mailkern::favorites::Favorite>> {
    db(&state)?
        .run(|c| mailkern::favorites::set(c, &favorites))
        .map_err(kern)
}

/// Kontofarben (Feature 39), nur auf diesem Gerät.
#[tauri::command]
pub fn account_colors_get(
    state: State<'_, Arc<AppState>>,
) -> CmdResult<std::collections::BTreeMap<String, String>> {
    db(&state)?
        .run(|c| mailkern::favorites::colors(c))
        .map_err(kern)
}

#[tauri::command]
pub fn account_color_set(
    state: State<'_, Arc<AppState>>,
    account_id: String,
    color: Option<String>,
) -> CmdResult<std::collections::BTreeMap<String, String>> {
    db(&state)?
        .run(|c| mailkern::favorites::set_color(c, &account_id, color.as_deref()))
        .map_err(kern)
}

#[tauri::command]
pub fn list_folders(
    state: State<'_, Arc<AppState>>,
    account_id: String,
) -> CmdResult<Vec<FolderView>> {
    db(&state)?
        .run(|c| store::list_folders(c, &account_id))
        .map_err(kern)
}

#[tauri::command]
pub fn list_messages(
    state: State<'_, Arc<AppState>>,
    account_id: String,
    folder_id: i64,
    offset: u32,
    limit: u32,
) -> CmdResult<Vec<MessageRow>> {
    db(&state)?
        .run(|c| store::list_messages(c, &account_id, folder_id, offset, limit))
        .map_err(kern)
}

/// Konversationen eines Ordners (Feature 33): Nachricht → Wurzel.
#[tauri::command]
pub fn message_threads(
    state: State<'_, Arc<AppState>>,
    account_id: String,
    folder_id: i64,
) -> CmdResult<store::Threads> {
    db(&state)?
        .run(|c| store::threads(c, &account_id, folder_id))
        .map_err(kern)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResult {
    hits: Vec<mailkern::search::Hit>,
    /// Noch nicht indizierte Nachrichten (Treffer können fehlen).
    pending: i64,
}

/// Holt einen begrenzten Teil des Index nach (ältere Nachrichten aus der
/// Zeit vor der Suche). Gibt die noch offene Anzahl zurück.
fn catch_up(db: &VaultDb, rounds: u32) -> CmdResult<i64> {
    for _ in 0..rounds {
        let n = db
            .run(|c| mailkern::search::index_pending(c, mailkern::search::INDEX_BATCH))
            .map_err(kern)?;
        if n == 0 {
            break;
        }
    }
    db.run(|c| mailkern::search::pending(c)).map_err(kern)
}

/// Lokale Volltextsuche im Tresor. Ohne Konto: alle Konten; mit Ordner nur
/// dieser Ordner des Kontos. Suchbegriffe werden nicht gespeichert.
#[tauri::command]
pub async fn search_messages(
    state: State<'_, Arc<AppState>>,
    query: String,
    account_id: Option<String>,
    folder_id: Option<i64>,
) -> CmdResult<SearchResult> {
    // Ausstehende entschlüsselte Kopien zuerst (nur wenn eingeschaltet).
    crate::crypto::index_encrypted(&state).await;
    let db = db(&state)?;
    tauri::async_runtime::spawn_blocking(move || {
        let pending = catch_up(&db, 5)?;
        let scope = mailkern::search::Scope {
            account: account_id,
            folder: folder_id,
        };
        let hits = db
            .run(|c| mailkern::search::search(c, &query, &scope))
            .map_err(kern)?;
        Ok(SearchResult { hits, pending })
    })
    .await
    .map_err(|_| "Interner Fehler.".to_owned())?
}

/// Server-Suche (IMAP `UID SEARCH`) in einem Ordner. Die Oberfläche zeigt
/// Konto und Ordner vorher an; der Nutzer löst die Suche ausdrücklich aus.
/// Suchbegriffe gehen an den Server dieses Kontos, werden aber weder
/// gespeichert noch protokolliert. Fehlende Treffer werden geladen.
#[tauri::command]
pub async fn server_search(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    account_id: String,
    folder_id: i64,
    query: String,
) -> CmdResult<SearchResult> {
    let mut q = mailkern::search::parse(&query).map_err(kern)?;
    db(&state)?
        .run(|c| mailkern::search::resolve_labels(c, &mut q))
        .map_err(kern)?;
    let criteria = mailkern::search::imap_criteria(&q).ok_or_else(|| {
        "Für die Server-Suche bitte ein Wort oder einen Filter wie from:, to:, subject:, after: angeben."
            .to_owned()
    })?;
    let db0 = db(&state)?;
    let name = db0
        .run(|c| mailkern::store::selectable_folder_name(c, &account_id, folder_id))
        .map_err(kern)?;
    let uids = with_session(
        &app,
        &state,
        &account_id,
        Resync::None,
        move |db, s, acc| {
            Box::pin(async move {
                mailkern::sync::server_search(s, acc, folder_id, &name, &criteria, db).await
            })
        },
    )
    .await?;
    let has_attachment = q.has_attachment;
    let hits = db0
        .run(|c| mailkern::search::hits_for_uids(c, &account_id, folder_id, &uids, has_attachment))
        .map_err(kern)?;
    Ok(SearchResult { hits, pending: 0 })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadResult {
    /// `ok`, `too_large` (nur Kopfzeilen geladen) oder `unparsable`.
    state: &'static str,
    view: Option<View>,
    /// Verschlüsselung und Signaturen; getrennt vom Inhalt anzuzeigen.
    crypto: Option<Crypto>,
    /// Per Autocrypt angebotener Schlüssel des Absenders (nur Anzeige;
    /// übernommen wird erst nach Bestätigung).
    autocrypt: Option<mailkern::openpgp::autocrypt::Offer>,
}

/// Öffnet eine Nachricht des Kontos: entschlüsselt mit den privaten
/// Schlüsseln genau dieses Kontos und prüft Signaturen gegen alle bekannten
/// öffentlichen Schlüssel. Klartext bleibt im Arbeitsspeicher.
pub(crate) async fn open_message(
    db: &VaultDb,
    account_id: &str,
    message_id: i64,
) -> CmdResult<Option<CmdResult<Opened>>> {
    let raw = db
        .run(|c| store::message_raw(c, account_id, message_id))
        .map_err(kern)?;
    let Some(raw) = raw else { return Ok(None) };
    let secrets = db
        .run(|c| keystore::secret_keys(c, account_id))
        .map_err(kern)?;
    let publics = db.run(|c| keystore::public_keys(c)).map_err(kern)?;
    let raw = Zeroizing::new(raw);
    let opened = tauri::async_runtime::spawn_blocking(move || {
        pgpmime::open(&raw, &secrets, &publics).map_err(kern)
    })
    .await
    .map_err(|_| "Interner Fehler.".to_owned())?;
    // #178: Klartext nur für die Sitzung, in der er angefordert wurde.
    db.check().map_err(kern)?;
    Ok(Some(opened))
}

/// Führt Entschlüsselung o. Ä. außerhalb des UI-Threads aus und gibt das
/// Ergebnis nur zurück, wenn die Sitzung von `db` danach noch gilt (#178).
pub(crate) async fn blocking_in_session<T: Send + 'static>(
    db: &VaultDb,
    f: impl FnOnce() -> mailkern::Result<T> + Send + 'static,
) -> CmdResult<T> {
    let r = tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|_| "Interner Fehler.".to_owned())?;
    db.check().map_err(kern)?;
    r.map_err(kern)
}

#[tauri::command]
pub async fn read_message(
    state: State<'_, Arc<AppState>>,
    account_id: String,
    message_id: i64,
) -> CmdResult<ReadResult> {
    let db = db(&state)?;
    let result = match open_message(&db, &account_id, message_id).await? {
        None => ReadResult {
            state: "too_large",
            view: None,
            crypto: None,
            autocrypt: None,
        },
        Some(Ok(o)) => {
            let autocrypt = db
                .run(|c| match store::message_raw(c, &account_id, message_id)? {
                    Some(raw) => mailkern::openpgp::autocrypt::offer(c, &raw, keystore::now()),
                    None => Ok(None),
                })
                .unwrap_or(None);
            ReadResult {
                state: "ok",
                view: Some(o.view),
                crypto: Some(o.crypto),
                autocrypt,
            }
        }
        Some(Err(_)) => ReadResult {
            state: "unparsable",
            view: None,
            crypto: None,
            autocrypt: None,
        },
    };
    // #178: Ein späterer Fehler (z. B. Autocrypt wegen Sperre) darf nie zu
    // einer Rückgabe des entschlüsselten Inhalts führen.
    db.check().map_err(kern)?;
    Ok(result)
}

/// Löscht Nachrichten: in den Papierkorb, im Papierkorb (oder ohne einen)
/// endgültig, das nur mit `permanent` nach Bestätigung in der Oberfläche.
/// Welche UIDs und Ordner betroffen sind, ermittelt der Kern aus dem Tresor.
#[tauri::command]
pub async fn delete_messages(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    account_id: String,
    folder_id: i64,
    message_ids: Vec<i64>,
    permanent: bool,
) -> CmdResult<Outcome> {
    let db = db(&state)?;
    let acc = db.run(|c| account::get(c, &account_id)).map_err(kern)?;
    let plan = db
        .run(|c| remove::plan(c, &acc.id, folder_id, &message_ids, permanent))
        .map_err(kern)?;
    // Im Hintergrund (#147): lokal sofort, der Server folgt beim Abgleich
    // (gezielt für Quelle und Papierkorb, gesammelt für 2 s; ohne Netz
    // beim nächsten Abgleich).
    let mut resync = vec![plan.folder_id];
    if let Some(trash) = &plan.trash
        && let Some(id) = db
            .run(|c| store::local_folders(c, &acc.id))
            .ok()
            .and_then(|l| l.into_iter().find(|f| &f.name == trash).map(|f| f.id))
    {
        resync.push(id);
    }
    let outcome = db
        .run(|c| remove::enqueue(c, &acc.id, &plan))
        .map_err(kern)?;
    sync_folders_soon(&app, &acc.id, resync);
    Ok(outcome)
}

/// Führt eine IMAP-Aktion für ein Konto aus (nicht gleichzeitig mit einem
/// Abgleich desselben Kontos; Sperre bricht ab). Danach Abgleich nach
/// `resync`: nichts, betroffene Ordner oder das Konto (#145).
pub(crate) async fn with_session<T, F>(
    app: &AppHandle,
    state: &AppState,
    account_id: &str,
    resync: Resync,
    f: F,
) -> CmdResult<T>
where
    F: for<'a> FnOnce(
        &'a VaultDb,
        &'a mut mailkern::imap::ImapSession,
        &'a str,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = mailkern::Result<T>> + Send + 'a>,
    >,
{
    db(state)?
        .run(|c| account::get(c, account_id))
        .map_err(kern)?;
    if !state.running.acquire(account_id, ACTION_WAIT).await {
        return Err(
            "Für dieses Konto läuft gerade ein Abgleich. Bitte gleich erneut versuchen.".into(),
        );
    }
    let result = async {
        // Nach dem Warten neu prüfen: Inzwischen gesperrt → kein Auftrag.
        let db = db(state)?;
        let acc = db.run(|c| account::get(c, account_id)).map_err(kern)?;
        let password = state
            .creds
            .load(&CredentialKey::new(&acc, Service::Imap))
            .map_err(kern)?
            .ok_or_else(|| kern(mailkern::Error::MissingCredentials))?;
        crate::cancellable(state, async {
            let mut s = imap::connect(&acc.imap, &acc.username, &password, &state.trust).await?;
            let r = f(&db, &mut s, &acc.id).await;
            let _ = s.logout().await;
            r
        })
        .await
    }
    .await;
    state.running.stop(account_id);
    if result.is_ok() {
        after_action(app, account_id, resync);
    }
    result
}

/// Nachrichten in einen anderen Ordner desselben Kontos verschieben.
#[tauri::command]
pub async fn move_messages(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    account_id: String,
    folder_id: i64,
    message_ids: Vec<i64>,
    target_folder_id: i64,
) -> CmdResult<usize> {
    let db = db(&state)?;
    let plan = db
        .run(|c| {
            mailkern::actions::move_plan(c, &account_id, folder_id, &message_ids, target_folder_id)
        })
        .map_err(kern)?;
    with_session(
        &app,
        &state,
        &account_id,
        Resync::Folders(vec![folder_id, target_folder_id]),
        move |db, s, acc| {
            Box::pin(async move { mailkern::actions::execute_move(db, s, acc, &plan).await })
        },
    )
    .await
}

/// Ordner anlegen (auf oberster Ebene oder unter `parent_folder_id`):
/// IMAP CREATE + SUBSCRIBE, danach lokal eingetragen. Gibt die Ordner-ID zurück.
#[tauri::command]
pub async fn create_folder(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    account_id: String,
    parent_folder_id: Option<i64>,
    name: String,
) -> CmdResult<i64> {
    let db = db(&state)?;
    let (full, delimiter) = db
        .run(|c| mailkern::folders::plan_create(c, &account_id, parent_folder_id, &name))
        .map_err(kern)?;
    with_session(
        &app,
        &state,
        &account_id,
        Resync::Account,
        move |db, s, acc| {
            Box::pin(async move {
                mailkern::folders::create(db, s, acc, &full, delimiter.as_deref()).await
            })
        },
    )
    .await
}

/// Ordner umbenennen (IMAP RENAME, Unterordner wandern mit; #137).
#[tauri::command]
pub async fn rename_folder(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    account_id: String,
    folder_id: i64,
    name: String,
) -> CmdResult<()> {
    let db = db(&state)?;
    let plan = db
        .run(|c| mailkern::folders::plan_rename(c, &account_id, folder_id, &name))
        .map_err(kern)?;
    with_session(
        &app,
        &state,
        &account_id,
        Resync::Account,
        move |db, s, acc| {
            Box::pin(async move { mailkern::folders::rename(db, s, acc, &plan).await })
        },
    )
    .await
}

/// Vor dem Löschen: Zahl der Nachrichten laut Server für die
/// Sicherheitsabfrage (prüft Spezialordner und Unterordner; #137).
#[tauri::command]
pub async fn folder_delete_check(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    account_id: String,
    folder_id: i64,
) -> CmdResult<u32> {
    let db = db(&state)?;
    let plan = db
        .run(|c| mailkern::folders::plan_delete(c, &account_id, folder_id))
        .map_err(kern)?;
    with_session(
        &app,
        &state,
        &account_id,
        Resync::None,
        move |_db, s, _acc| {
            Box::pin(async move { mailkern::folders::server_count(s, &plan).await })
        },
    )
    .await
}

/// Ordner löschen (IMAP DELETE) samt Nachrichten; nur mit der bestätigten
/// Nachrichtenzahl (`confirmed`), die der Server noch melden muss (#137).
#[tauri::command]
pub async fn delete_folder(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    account_id: String,
    folder_id: i64,
    confirmed: u32,
) -> CmdResult<()> {
    let db = db(&state)?;
    let plan = db
        .run(|c| mailkern::folders::plan_delete(c, &account_id, folder_id))
        .map_err(kern)?;
    with_session(
        &app,
        &state,
        &account_id,
        Resync::Account,
        move |db, s, acc| {
            Box::pin(async move { mailkern::folders::delete(db, s, acc, &plan, confirmed).await })
        },
    )
    .await
}

/// Regeln (Liste im Tresor, Reihenfolge = Prüfreihenfolge).
#[tauri::command]
pub fn rules_list(state: State<'_, Arc<AppState>>) -> CmdResult<Vec<mailkern::rules::Rule>> {
    db(&state)?.run(|c| mailkern::rules::list(c)).map_err(kern)
}

#[tauri::command]
pub fn rules_save(
    state: State<'_, Arc<AppState>>,
    rule: mailkern::rules::Rule,
) -> CmdResult<mailkern::rules::Rule> {
    db(&state)?
        .run(|c| mailkern::rules::save(c, rule))
        .map_err(kern)
}

#[tauri::command]
pub fn rules_delete(state: State<'_, Arc<AppState>>, id: String) -> CmdResult<()> {
    db(&state)?
        .run(|c| mailkern::rules::delete(c, &id))
        .map_err(kern)
}

#[tauri::command]
pub fn rules_reorder(state: State<'_, Arc<AppState>>, id: String, up: bool) -> CmdResult<()> {
    db(&state)?
        .run(|c| mailkern::rules::reorder(c, &id, up))
        .map_err(kern)
}

#[tauri::command]
pub fn rules_log(state: State<'_, Arc<AppState>>) -> CmdResult<Vec<mailkern::rules::LogEntry>> {
    db(&state)?.run(|c| mailkern::rules::log(c)).map_err(kern)
}

/// Regeln jetzt auf einen Ordner anwenden.
#[tauri::command]
pub async fn rules_run(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    account_id: String,
    folder_id: i64,
) -> CmdResult<mailkern::rules::RunReport> {
    with_session(
        &app,
        &state,
        &account_id,
        Resync::Account,
        move |db, s, acc| {
            Box::pin(async move { mailkern::rules::run_folder(db, s, acc, folder_id).await })
        },
    )
    .await
}

/// Labels (Liste im Tresor).
#[tauri::command]
pub fn labels_list(state: State<'_, Arc<AppState>>) -> CmdResult<Vec<mailkern::labels::Label>> {
    db(&state)?.run(|c| mailkern::labels::list(c)).map_err(kern)
}

#[tauri::command]
pub fn label_create(
    state: State<'_, Arc<AppState>>,
    name: String,
) -> CmdResult<mailkern::labels::Label> {
    db(&state)?
        .run(|c| mailkern::labels::create(c, &name))
        .map_err(kern)
}

#[tauri::command]
pub fn label_rename(
    state: State<'_, Arc<AppState>>,
    keyword: String,
    name: String,
) -> CmdResult<mailkern::labels::Label> {
    db(&state)?
        .run(|c| mailkern::labels::rename(c, &keyword, &name))
        .map_err(kern)
}

/// Farbe eines Labels auf diesem Gerät (Palettenschlüssel oder `None`).
#[tauri::command]
pub fn label_set_color(
    state: State<'_, Arc<AppState>>,
    keyword: String,
    color: Option<String>,
) -> CmdResult<mailkern::labels::Label> {
    db(&state)?
        .run(|c| mailkern::labels::set_color(c, &keyword, color.as_deref()))
        .map_err(kern)
}

#[tauri::command]
pub fn label_delete(state: State<'_, Arc<AppState>>, keyword: String) -> CmdResult<()> {
    db(&state)?
        .run(|c| mailkern::labels::delete(c, &keyword))
        .map_err(kern)
}

/// Label an Nachrichten setzen oder entfernen (erst Server, dann lokal).
#[tauri::command]
pub async fn set_message_label(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    account_id: String,
    folder_id: i64,
    message_ids: Vec<i64>,
    keyword: String,
    on: bool,
) -> CmdResult<usize> {
    with_session(
        &app,
        &state,
        &account_id,
        Resync::Folders(vec![folder_id]),
        move |db, s, acc| {
            Box::pin(async move {
                mailkern::labels::set(db, s, acc, folder_id, &message_ids, &keyword, on).await
            })
        },
    )
    .await
}

/// Nachrichten in den Archivordner des Kontos verschieben.
#[tauri::command]
pub async fn archive_messages(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    account_id: String,
    folder_id: i64,
    message_ids: Vec<i64>,
) -> CmdResult<usize> {
    let db = db(&state)?;
    let target = db
        .run(|c| mailkern::actions::archive_folder(c, &account_id))
        .map_err(kern)?
        .ok_or("Dieses Konto hat keinen Archivordner.")?;
    move_messages(app, state, account_id, folder_id, message_ids, target).await
}

/// Markierung setzen oder entfernen (`flagged`: Fahne, `seen`: gelesen).
#[tauri::command]
pub async fn set_message_flag(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    account_id: String,
    folder_id: i64,
    message_ids: Vec<i64>,
    flag: mailkern::actions::Flag,
    on: bool,
) -> CmdResult<usize> {
    with_session(
        &app,
        &state,
        &account_id,
        Resync::Folders(vec![folder_id]),
        move |db, s, acc| {
            Box::pin(async move {
                mailkern::actions::set_flag(db, s, acc, folder_id, &message_ids, flag, on).await
            })
        },
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::Running;
    use std::sync::Arc;
    use std::time::Duration;

    /// Issue #75: Eine Nutzeraktion wartet auf kurze Hintergrundarbeit am
    /// Konto, statt sofort abzubrechen; ohne Freigabe gibt sie nach der
    /// Frist auf und das Konto bleibt beim Halter.
    #[test]
    fn aktion_wartet_auf_laufende_kontoarbeit() {
        tauri::async_runtime::block_on(async {
            let r = Arc::new(Running::default());
            assert!(r.start("konto-a"));
            // Anderes Konto ist frei.
            assert!(r.acquire("konto-b", Duration::ZERO).await);
            // Ohne Freigabe: Frist läuft ab.
            assert!(!r.acquire("konto-a", Duration::from_millis(150)).await);
            // Freigabe während des Wartens.
            let r2 = r.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(Duration::from_millis(200)).await;
                r2.stop("konto-a");
            });
            assert!(r.acquire("konto-a", Duration::from_secs(5)).await);
            // Jetzt gehört das Konto der Aktion.
            assert!(!r.start("konto-a"));
        });
    }
}

#[cfg(test)]
mod resync_tests {
    use super::queue_folders;

    // #145: Folgeaktionen teilen einen Abgleich; jedes Konto für sich.
    #[test]
    fn ordner_sammeln() {
        let mut p = Vec::new();
        assert!(queue_folders(&mut p, "a", vec![3, 7, 3]));
        assert!(!queue_folders(&mut p, "a", vec![7, 9]));
        assert!(queue_folders(&mut p, "b", vec![1]));
        assert_eq!(
            p,
            vec![("a".to_owned(), vec![3, 7, 9]), ("b".to_owned(), vec![1])]
        );
    }
}
