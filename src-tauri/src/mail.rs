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
use std::time::Duration;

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

/// Abstand zwischen automatischen Abgleichen (Konzept: zehn Minuten).
pub const SYNC_INTERVAL: Duration = Duration::from_secs(10 * 60);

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
}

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
            let r = sync::sync_account(&mut s, &acc.id, &db).await;
            let _ = s.logout().await;
            r
        })
        .await?;
        // Neue ungelesene Nachrichten im Posteingang melden (nicht beim
        // ersten Abgleich eines Kontos).
        if let Some(mark) = mark
            && let Ok((total, list)) = db.run(|c| store::new_inbox_messages(c, account_id, mark, 3))
        {
            crate::notify::new_mail(app, &acc.name, total, &list);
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

/// Gleicht alle Konten ab (nach dem Entsperren und alle zehn Minuten).
pub(crate) async fn sync_all(app: &AppHandle, state: &AppState) {
    let Ok(db) = db(state) else { return };
    let Ok(accounts) = db.run(|c| account::list(c)) else {
        return;
    };
    for a in accounts {
        // Fehler einzelner Konten melden, die anderen trotzdem abgleichen.
        let _ = run_sync(app, state, &a.id).await;
        // Wartende Nachrichten senden, fehlende Kopien nachholen.
        let _ = crate::outbox::process(app, state, &a.id).await;
        // Suchindex für ältere Nachrichten schrittweise nachholen.
        let idx = db.clone();
        let _ = tauri::async_runtime::spawn_blocking(move || catch_up(&idx, 25)).await;
        if state.vault().is_none_or(|v| !v.is_unlocked()) {
            return;
        }
    }
}

#[tauri::command]
pub async fn sync_account(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    account_id: String,
) -> CmdResult<Report> {
    run_sync(&app, &state, &account_id).await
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

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadResult {
    /// `ok`, `too_large` (nur Kopfzeilen geladen) oder `unparsable`.
    state: &'static str,
    view: Option<View>,
    /// Verschlüsselung und Signaturen; getrennt vom Inhalt anzuzeigen.
    crypto: Option<Crypto>,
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
    Ok(Some(opened))
}

#[tauri::command]
pub async fn read_message(
    state: State<'_, Arc<AppState>>,
    account_id: String,
    message_id: i64,
) -> CmdResult<ReadResult> {
    let db = db(&state)?;
    Ok(match open_message(&db, &account_id, message_id).await? {
        None => ReadResult {
            state: "too_large",
            view: None,
            crypto: None,
        },
        Some(Ok(o)) => ReadResult {
            state: "ok",
            view: Some(o.view),
            crypto: Some(o.crypto),
        },
        Some(Err(_)) => ReadResult {
            state: "unparsable",
            view: None,
            crypto: None,
        },
    })
}

/// Löscht Nachrichten: in den Papierkorb, im Papierkorb (oder ohne einen)
/// endgültig, das nur mit `permanent` nach Bestätigung in der Oberfläche.
/// Welche UIDs und Ordner betroffen sind, ermittelt der Kern aus dem Tresor.
#[tauri::command]
pub async fn delete_messages(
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
    // Nicht gleichzeitig mit einem Abgleich desselben Kontos.
    if !state.running.start(&acc.id) {
        return Err(
            "Für dieses Konto läuft gerade ein Abgleich. Bitte gleich erneut versuchen.".into(),
        );
    }
    let result = async {
        let password = state
            .creds
            .load(&CredentialKey::new(&acc, Service::Imap))
            .map_err(kern)?
            .ok_or_else(|| kern(mailkern::Error::MissingCredentials))?;
        crate::cancellable(&state, async {
            let mut s = imap::connect(&acc.imap, &acc.username, &password, &state.trust).await?;
            let r = remove::execute(&db, &mut s, &acc.id, &plan).await;
            let _ = s.logout().await;
            r
        })
        .await
    }
    .await;
    state.running.stop(&acc.id);
    result
}
