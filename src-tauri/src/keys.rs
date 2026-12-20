//! Befehle für OpenPGP-Schlüssel.
//!
//! Vertrauensgrenze: Schlüsseldateien sind fremde Eingabe (Größe begrenzt,
//! Selbstsignaturen geprüft). Dateien wählt der Nutzer im Systemdialog des
//! Kerns; private Schlüsseldaten gehen nie an die Oberfläche zurück.
//! Braucht ein privater Schlüssel eine Passphrase, bleibt die Datei bis zur
//! Eingabe im Arbeitsspeicher und wird bei der Sperre verworfen.

use std::sync::{Arc, Mutex};

use mailkern::openpgp::keystore::{self, ImportResult, StoredKey};
use mailkern::openpgp::online;
use mailkern::store::{Db, VaultDb};
use serde::Serialize;
use tauri::{AppHandle, Emitter, State};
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

#[derive(Clone, Serialize)]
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

pub(crate) fn run_import(
    state: &AppState,
    data: Zeroizing<Vec<u8>>,
    passphrase: Option<&str>,
    account: Option<String>,
) -> CmdResult<ImportOutcome> {
    // Nach dem Import: bisher nicht entschlüsselbare Nachrichten erneut für
    // die Suche versuchen (nur wirksam, wenn die Suche eingeschaltet ist).
    let r = db(state)?.run(|c| {
        let r = keystore::import(c, &data, passphrase, account.as_deref());
        if r.is_ok() {
            mailkern::decrypted::retry_failed(c)?;
        }
        r
    });
    match r {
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
        let r = db(&st)?.run(|c| {
            let r = keystore::import(c, &data, Some(&pw), account.as_deref());
            if r.is_ok() {
                mailkern::decrypted::retry_failed(c)?;
            }
            r
        });
        match r {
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

// ------------------------------------------------------------ Online-Suche

/// Gefundene Schlüssel der letzten Suche. Übernommen wird nur, was hier liegt;
/// die Oberfläche nennt nur den Fingerabdruck. Bei der Sperre verworfen.
#[derive(Default)]
pub(crate) struct FoundKeys(Mutex<Vec<online::Found>>);

impl FoundKeys {
    pub(crate) fn clear(&self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FoundKey {
    #[serde(flatten)]
    info: mailkern::openpgp::keys::KeyInfo,
    sources: Vec<online::Source>,
    /// Bereits im Tresor (gleicher Fingerabdruck).
    stored: bool,
}

/// Sucht Schlüssel für eine Adresse im WKD der Domain und bei
/// keys.openpgp.org. Nur auf ausdrückliche Aktion des Nutzers.
#[tauri::command]
pub async fn lookup_keys(
    state: State<'_, Arc<AppState>>,
    email: String,
) -> CmdResult<Vec<FoundKey>> {
    let db = db(&state)?;
    let dir = online::Directory::new(&state.trust).map_err(|e| e.to_string())?;
    let found = crate::cancellable(&state, dir.lookup(&email)).await?;
    let stored: Vec<String> = db
        .run(|c| keystore::list(c))
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|k| k.info.fingerprint)
        .collect();
    let out = found
        .iter()
        .map(|f| FoundKey {
            info: f.info.clone(),
            sources: f.sources.clone(),
            stored: stored.contains(&f.info.fingerprint),
        })
        .collect();
    *state.found_keys.0.lock().unwrap_or_else(|e| e.into_inner()) = found;
    Ok(out)
}

/// Übernimmt einen Schlüssel aus der letzten Suche (nur öffentlicher Teil).
#[tauri::command]
pub fn import_found_key(
    state: State<'_, Arc<AppState>>,
    fingerprint: String,
) -> CmdResult<ImportOutcome> {
    let data = state
        .found_keys
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|f| f.info.fingerprint.eq_ignore_ascii_case(&fingerprint))
        .ok_or_else(|| "Dieser Schlüssel stammt nicht aus der letzten Suche.".to_owned())?
        .public_bytes()
        .map_err(|e| e.to_string())?;
    let data = Zeroizing::new(data);
    run_import(&state, data, None, None)
}

/// Veröffentlicht den öffentlichen Teil des eigenen Schlüssels eines Kontos
/// bei keys.openpgp.org für die Kontoadresse.
#[tauri::command]
pub async fn publish_key(
    state: State<'_, Arc<AppState>>,
    account_id: String,
) -> CmdResult<online::PublishStatus> {
    let db = db(&state)?;
    let acc = db
        .run(|c| mailkern::account::get(c, &account_id))
        .map_err(|e| e.to_string())?;
    let own = db
        .run(|c| keystore::own_keys(c, &acc.id, keystore::now()))
        .map_err(|e| e.to_string())?;
    let cert = own
        .signer
        .or(own.encrypt)
        .ok_or_else(|| mailkern::Error::NoOwnKey.to_string())?
        .strip_secret_key_material();
    let email = acc.email.trim().to_lowercase();
    let info = mailkern::openpgp::keys::evaluate(&cert, keystore::now());
    if !info.emails.contains(&email) {
        return Err("Der eigene Schlüssel enthält die Adresse des Kontos nicht.".into());
    }
    let dir = online::Directory::new(&state.trust).map_err(|e| e.to_string())?;
    crate::cancellable(&state, dir.publish(&cert, &[email])).await
}

// ------------------------------------------------------------ Ablegen

/// Ereignis an die Oberfläche: abgelegte Schlüsseldateien wurden importiert.
pub const EVENT_KEYS_DROPPED: &str = "schluessel-abgelegt";

/// Höchstzahl an Dateien je Ablegen.
const MAX_DROPPED: usize = 5;

/// Importiert Dateien, die der Nutzer auf das Fenster gezogen hat. Die Pfade
/// stammen vom Betriebssystem (Ablegen-Ereignis), nicht von der Oberfläche.
/// Nur aktiv, solange die Schlüsselverwaltung offen ist; nur öffentliche
/// Schlüssel (private brauchen eine Kontozuordnung und werden abgelehnt).
pub(crate) fn import_dropped(app: &AppHandle, state: &AppState, paths: &[std::path::PathBuf]) {
    if !state.key_drop.load(std::sync::atomic::Ordering::SeqCst) || db(state).is_err() {
        return;
    }
    let mut results = Vec::new();
    let mut errors = Vec::new();
    for path in paths.iter().take(MAX_DROPPED) {
        let ok_ext = path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
            ["asc", "gpg", "pgp", "key", "pub"].contains(&e.to_ascii_lowercase().as_str())
        });
        let meta = std::fs::symlink_metadata(path);
        let ok = ok_ext
            && meta
                .as_ref()
                .is_ok_and(|m| m.is_file() && m.len() as usize <= keystore::MAX_IMPORT);
        if !ok {
            errors.push("Nur Schlüsseldateien (.asc, .gpg, .pgp, .key, .pub) bis 1 MB.".to_owned());
            continue;
        }
        match std::fs::read(path) {
            Ok(data) => match run_import(state, Zeroizing::new(data), None, None) {
                Ok(o) => results.extend(o.results),
                Err(e) => errors.push(e),
            },
            Err(_) => errors.push("Datei kann nicht gelesen werden.".to_owned()),
        }
    }
    if paths.len() > MAX_DROPPED {
        errors.push(format!("Höchstens {MAX_DROPPED} Dateien auf einmal."));
    }
    errors.dedup();
    let _ = app.emit(EVENT_KEYS_DROPPED, DroppedEvent { results, errors });
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct DroppedEvent {
    results: Vec<ImportResult>,
    errors: Vec<String>,
}

/// Schaltet das Ablegen von Schlüsseldateien ein, solange die
/// Schlüsselverwaltung angezeigt wird.
#[tauri::command]
pub fn set_key_drop(state: State<'_, Arc<AppState>>, enabled: bool) {
    state
        .key_drop
        .store(enabled, std::sync::atomic::Ordering::SeqCst);
}

// ------------------------------------------- Erzeugen, Exportieren, Autocrypt

/// Erzeugt ein neues Schlüsselpaar für das Konto (Etappe 19).
#[tauri::command]
pub async fn generate_key(
    state: State<'_, Arc<AppState>>,
    account_id: String,
) -> CmdResult<mailkern::openpgp::keys::KeyInfo> {
    let db = db(&state)?;
    tauri::async_runtime::spawn_blocking(move || {
        db.run(|c| keystore::generate(c, &account_id, keystore::now()))
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|_| "Interner Fehler.".to_owned())?
}

/// Exportiert einen Schlüssel in eine Datei, die der Nutzer im Systemdialog
/// des Kerns wählt. Privat nur mit Passphrase (mindestens 12 Zeichen); die
/// privaten Daten gehen nie an die Oberfläche. `false`: Dialog abgebrochen.
#[tauri::command]
pub async fn export_key(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    fingerprint: String,
    secret: bool,
    passphrase: Option<String>,
) -> CmdResult<bool> {
    let passphrase = passphrase.map(Zeroizing::new);
    let vault = state
        .vault()
        .ok_or_else(|| tresor::Error::Locked.to_string())?;
    let session = vault.current_session();
    let db = db(&state)?;
    // Erst erzeugen (prüft Passphrase und Schlüssel), dann den Dialog zeigen.
    let data: Zeroizing<Vec<u8>> = {
        let fpr = fingerprint.clone();
        let pw = passphrase.clone();
        tauri::async_runtime::spawn_blocking(move || {
            db.run(|c| {
                if secret {
                    keystore::export_secret(
                        c,
                        &fpr,
                        pw.as_deref().map(|s| s.as_str()).unwrap_or(""),
                    )
                } else {
                    keystore::export_public(c, &fpr).map(Zeroizing::new)
                }
            })
            .map_err(|e| e.to_string())
        })
        .await
        .map_err(|_| "Interner Fehler.".to_owned())??
    };
    let short: String = fingerprint
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .rev()
        .take(16)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let name = format!(
        "{short}-{}.asc",
        if secret { "privat" } else { "oeffentlich" }
    );
    let app2 = app.clone();
    let chosen = tauri::async_runtime::spawn_blocking(move || {
        let mut d = app2
            .dialog()
            .file()
            .set_file_name(&name)
            .set_title(if secret {
                "Privaten Schlüssel exportieren"
            } else {
                "Öffentlichen Schlüssel exportieren"
            })
            .add_filter("OpenPGP-Schlüssel", &["asc"]);
        if let Ok(dir) = tauri::Manager::path(&app2).document_dir() {
            d = d.set_directory(dir);
        }
        d.blocking_save_file()
    })
    .await
    .map_err(|_| "Interner Fehler.".to_owned())?;
    let Some(chosen) = chosen else {
        return Ok(false);
    };
    let path = chosen
        .into_path()
        .map_err(|_| "Dieser Speicherort wird nicht unterstützt.".to_owned())?;
    if vault.current_session() != session || session.is_none() {
        return Err(mailkern::Error::Cancelled.to_string());
    }
    // #179: Nach einer Sperre während des Schreibens bleibt keine Datei.
    let v = vault.clone();
    tauri::async_runtime::spawn_blocking(move || {
        mailkern::export::write_checked(&path, &data, || v.current_session() == session)
    })
    .await
    .map_err(|_| "Interner Fehler.".to_owned())?
    .map_err(|e| e.to_string())?;
    Ok(true)
}

#[tauri::command]
pub fn autocrypt_get(state: State<'_, Arc<AppState>>) -> CmdResult<bool> {
    db(&state)?
        .run(|c| mailkern::openpgp::autocrypt::enabled(c))
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn autocrypt_set(state: State<'_, Arc<AppState>>, enabled: bool) -> CmdResult<()> {
    db(&state)?
        .run(|c| mailkern::openpgp::autocrypt::set_enabled(c, enabled))
        .map_err(|e| e.to_string())
}

/// Übernimmt den per Autocrypt angebotenen Schlüssel einer Nachricht nach
/// Bestätigung. Der Kern liest Kopfzeile und Schlüssel selbst aus der
/// Nachricht dieses Kontos; nie ein Ersatz für einen vorhandenen Schlüssel.
#[tauri::command]
pub fn autocrypt_import(
    state: State<'_, Arc<AppState>>,
    account_id: String,
    message_id: i64,
) -> CmdResult<mailkern::openpgp::keys::KeyInfo> {
    db(&state)?
        .run(|c| {
            let raw = mailkern::store::message_raw(c, &account_id, message_id)?
                .ok_or(mailkern::Error::NotFound)?;
            mailkern::openpgp::autocrypt::accept(c, &raw, keystore::now())
        })
        .map_err(|e| e.to_string())
}
