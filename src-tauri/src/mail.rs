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
use mailkern::mime::{self, View};
use mailkern::store::{self, Db, FolderView, MessageRow, VaultDb};
use mailkern::sync::{self, Report};
use serde::Serialize;
use tauri::{AppHandle, Emitter, State};

use crate::{AppState, CmdResult};

/// Ereignis an die Oberfläche: Stand eines Abgleichs.
pub const EVENT_SYNC: &str = "abgleich";

/// Abstand zwischen automatischen Abgleichen (Konzept: zehn Minuten).
pub const SYNC_INTERVAL: Duration = Duration::from_secs(10 * 60);

/// Konten, die gerade abgeglichen werden (kein doppelter Lauf).
#[derive(Default)]
pub(crate) struct Running(Mutex<HashSet<String>>);

impl Running {
    fn start(&self, id: &str) -> bool {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id.to_owned())
    }
    fn stop(&self, id: &str) {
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
    let result = async {
        let db = db(state)?;
        let acc = db.run(|c| account::get(c, account_id)).map_err(kern)?;
        let password = state
            .creds
            .load(&CredentialKey::new(&acc, Service::Imap))
            .map_err(kern)?
            .ok_or_else(|| kern(mailkern::Error::MissingCredentials))?;
        crate::cancellable(state, async {
            let mut s = imap::connect(&acc.imap, &acc.username, &password, &state.trust).await?;
            let r = sync::sync_account(&mut s, &acc.id, &db).await;
            let _ = s.logout().await;
            r
        })
        .await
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
pub struct ReadResult {
    /// `ok`, `too_large` (nur Kopfzeilen geladen) oder `unparsable`.
    state: &'static str,
    view: Option<View>,
}

#[tauri::command]
pub async fn read_message(
    state: State<'_, Arc<AppState>>,
    account_id: String,
    message_id: i64,
) -> CmdResult<ReadResult> {
    let raw = db(&state)?
        .run(|c| store::message_raw(c, &account_id, message_id))
        .map_err(kern)?;
    let Some(raw) = raw else {
        return Ok(ReadResult {
            state: "too_large",
            view: None,
        });
    };
    // Einlesen außerhalb des UI-Threads.
    let view = tauri::async_runtime::spawn_blocking(move || mime::view(&raw))
        .await
        .map_err(|_| "Interner Fehler.".to_owned())?;
    Ok(match view {
        Ok(v) => ReadResult {
            state: "ok",
            view: Some(v),
        },
        Err(_) => ReadResult {
            state: "unparsable",
            view: None,
        },
    })
}
