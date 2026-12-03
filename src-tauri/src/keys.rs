//! Befehle für OpenPGP-Schlüssel.
//!
//! Vertrauensgrenze: Schlüsseldateien sind fremde Eingabe (Größe begrenzt,
//! Selbstsignaturen geprüft). Dateien wählt der Nutzer im Systemdialog des
//! Kerns; private Schlüsseldaten gehen nie an die Oberfläche zurück.
//! Braucht ein privater Schlüssel eine Passphrase, bleibt die Datei bis zur
//! Eingabe im Arbeitsspeicher und wird bei der Sperre verworfen.

use std::sync::{Arc, Mutex};

use mailkern::openpgp::keystore::{self, ImportResult, StoredKey};
use mailkern::store::{Db, VaultDb};
use serde::Serialize;
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;
use zeroize::Zeroizing;

use crate::{AppState, CmdResult};

/// Schlüsseldaten und Zielkonto.
type PendingImport = (Zeroizing<Vec<u8>>, Option<String>);

/// Datei, die auf die Passphrase wartet.
#[derive(Default)]
pub(crate) struct Pending(Mutex<Option<PendingImport>>);

impl Pending {
    pub(crate) fn clear(&self) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
    fn put(&self, data: Zeroizing<Vec<u8>>, account: Option<String>) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some((data, account));
    }
    fn take(&self) -> Option<PendingImport> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).take()
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportOutcome {
    /// `true`: Passphrase nötig; danach `import_keys_pending` aufrufen.
    needs_passphrase: bool,
    cancelled: bool,
    results: Vec<ImportResult>,
}

fn db(state: &AppState) -> CmdResult<VaultDb> {
    state
        .vault()
        .and_then(VaultDb::new)
        .ok_or_else(|| tresor::Error::Locked.to_string())
}

fn run_import(
    state: &AppState,
    data: Zeroizing<Vec<u8>>,
    passphrase: Option<&str>,
    account: Option<String>,
) -> CmdResult<ImportOutcome> {
    match db(state)?.run(|c| keystore::import(c, &data, passphrase, account.as_deref())) {
        Ok(results) => Ok(ImportOutcome {
            needs_passphrase: false,
            cancelled: false,
            results,
        }),
        Err(mailkern::Error::PassphraseRequired) => {
            state.pending_keys.put(data, account);
            Ok(ImportOutcome {
                needs_passphrase: true,
                cancelled: false,
                results: Vec::new(),
            })
        }
        Err(e) => Err(e.to_string()),
    }
}

#[tauri::command]
pub fn list_keys(state: State<'_, Arc<AppState>>) -> CmdResult<Vec<StoredKey>> {
    db(&state)?
        .run(|c| keystore::list(c))
        .map_err(|e| e.to_string())
}

/// Eingefügter Text (ASCII-Armor).
#[tauri::command]
pub async fn import_keys_text(
    state: State<'_, Arc<AppState>>,
    text: String,
    passphrase: Option<String>,
    account_id: Option<String>,
) -> CmdResult<ImportOutcome> {
    let data = Zeroizing::new(text.into_bytes());
    let pw = passphrase.map(Zeroizing::new);
    let st = Arc::clone(&state);
    tauri::async_runtime::spawn_blocking(move || {
        run_import(&st, data, pw.as_deref().map(|s| s.as_str()), account_id)
    })
    .await
    .map_err(|_| "Interner Fehler.".to_owned())?
}

/// Datei über den Systemdialog des Kerns.
#[tauri::command]
pub async fn import_keys_file(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    account_id: Option<String>,
) -> CmdResult<ImportOutcome> {
    let picked = tauri::async_runtime::spawn_blocking(move || {
        app.dialog()
            .file()
            .set_title("OpenPGP-Schlüssel importieren")
            .add_filter(
                "OpenPGP-Schlüssel",
                &["asc", "gpg", "pgp", "key", "pub", "sec"],
            )
            .blocking_pick_file()
    })
    .await
    .map_err(|_| "Interner Fehler.".to_owned())?;
    let Some(picked) = picked else {
        return Ok(ImportOutcome {
            needs_passphrase: false,
            cancelled: true,
            results: Vec::new(),
        });
    };
    let path = picked
        .into_path()
        .map_err(|_| "Dieser Speicherort wird nicht unterstützt.".to_owned())?;
    let st = Arc::clone(&state);
    tauri::async_runtime::spawn_blocking(move || {
        let meta =
            std::fs::metadata(&path).map_err(|_| "Datei kann nicht gelesen werden.".to_owned())?;
        if !meta.is_file() || meta.len() as usize > keystore::MAX_IMPORT {
            return Err("Datei ist zu groß (höchstens 1 MB) oder keine Datei.".to_owned());
        }
        let data = Zeroizing::new(
            std::fs::read(&path).map_err(|_| "Datei kann nicht gelesen werden.".to_owned())?,
        );
        run_import(&st, data, None, account_id)
    })
    .await
    .map_err(|_| "Interner Fehler.".to_owned())?
}

/// Zuletzt gewählte Datei mit Passphrase importieren.
#[tauri::command]
pub async fn import_keys_pending(
    state: State<'_, Arc<AppState>>,
    passphrase: String,
) -> CmdResult<ImportOutcome> {
    let pw = Zeroizing::new(passphrase);
    let (data, account) = state
        .pending_keys
        .take()
        .ok_or_else(|| "Kein Import wartet auf eine Passphrase.".to_owned())?;
    let st = Arc::clone(&state);
    tauri::async_runtime::spawn_blocking(move || {
        match db(&st)?.run(|c| keystore::import(c, &data, Some(&pw), account.as_deref())) {
            Ok(results) => Ok(ImportOutcome {
                needs_passphrase: false,
                cancelled: false,
                results,
            }),
            Err(mailkern::Error::WrongPassphrase) => {
                // Für einen weiteren Versuch behalten.
                st.pending_keys.put(data, account);
                Err(mailkern::Error::WrongPassphrase.to_string())
            }
            Err(e) => Err(e.to_string()),
        }
    })
    .await
    .map_err(|_| "Interner Fehler.".to_owned())?
}

#[tauri::command]
pub fn cancel_key_import(state: State<'_, Arc<AppState>>) {
    state.pending_keys.clear();
}

#[tauri::command]
pub fn delete_key(state: State<'_, Arc<AppState>>, fingerprint: String) -> CmdResult<()> {
    db(&state)?
        .run(|c| keystore::delete(c, &fingerprint))
        .map_err(|e| e.to_string())
}
