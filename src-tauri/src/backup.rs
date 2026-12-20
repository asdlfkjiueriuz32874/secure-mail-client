//! Sicherung und Wiederherstellung (Konzept Abschn. 7) sowie „Master-Passwort
//! vergessen“.
//!
//! - Das Wiederherstellungsgeheimnis erzeugt der Kern; die Oberfläche zeigt es
//!   genau einmal an. Danach gibt es keinen Befehl, der es erneut liefert.
//! - Speicher- und Öffnen-Dialog öffnet der Kern; die Oberfläche kennt keine
//!   Pfade. Gelesen werden höchstens [`tresor::backup::MAX_BACKUP`] Bytes.
//! - Wiederhergestellte Sendeaufträge bleiben angehalten („Versandstatus
//!   unklar“), bis der Nutzer sie geprüft und ausdrücklich erneut gesendet hat.
//! - Zurücksetzen löscht nur die Tresordateien und die Hinweisdatei für den
//!   gesperrten Zustand, nach ausdrücklicher Bestätigung.

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use mailkern::backup::{self, Contents};
use mailkern::store::{Db, VaultDb};
use serde::Serialize;
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;
use zeroize::Zeroizing;

use crate::{AppState, CmdResult};

/// Wort, das zum Zurücksetzen eingegeben werden muss.
pub(crate) const RESET_WORD: &str = "ZURÜCKSETZEN";
/// Dateiendung der Sicherung.
const EXT: &str = backup::EXTENSION;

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
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn internal<E>(_: E) -> String {
    "Interner Fehler.".to_owned()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupStatus {
    has_secret: bool,
    last_backup: Option<i64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupResult {
    /// `false`: Dialog abgebrochen.
    done: bool,
    contents: Option<Contents>,
}

#[tauri::command]
pub fn backup_status(state: State<'_, Arc<AppState>>) -> CmdResult<BackupStatus> {
    let db = db(&state)?;
    let (has_secret, last_backup) = db
        .run(|c| Ok((backup::has_secret(c)?, backup::last_backup(c)?)))
        .map_err(kern)?;
    Ok(BackupStatus {
        has_secret,
        last_backup,
    })
}

/// Erzeugt ein neues Wiederherstellungsgeheimnis und gibt es einmalig zurück.
#[tauri::command]
pub fn backup_new_secret(state: State<'_, Arc<AppState>>) -> CmdResult<String> {
    let db = db(&state)?;
    let s = db.run(|c| backup::new_secret(c)).map_err(kern)?;
    Ok(s.as_str().to_owned())
}

/// Erstellt eine Sicherung; Speicherort wählt der Nutzer im Systemdialog.
#[tauri::command]
pub async fn backup_create(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
) -> CmdResult<BackupResult> {
    let vault = state
        .vault()
        .ok_or_else(|| tresor::Error::Locked.to_string())?;
    let session = vault.current_session();
    let db = db(&state)?;
    if !db.run(|c| backup::has_secret(c)).map_err(kern)? {
        return Err("Zuerst ein Wiederherstellungsgeheimnis einrichten.".into());
    }
    let name = backup::file_name(now(), &mailkern::dav::ical::system_zone());
    let app2 = app.clone();
    let chosen = tauri::async_runtime::spawn_blocking(move || {
        let mut d = app2
            .dialog()
            .file()
            .set_title("Sicherung speichern")
            .set_file_name(name)
            .add_filter("Sicherung", &[EXT]);
        if let Ok(dir) = tauri::Manager::path(&app2).document_dir() {
            d = d.set_directory(dir);
        }
        d.blocking_save_file()
    })
    .await
    .map_err(internal)?;
    let Some(chosen) = chosen else {
        return Ok(BackupResult {
            done: false,
            contents: None,
        });
    };
    let path = chosen
        .into_path()
        .map_err(|_| "Dieser Speicherort wird nicht unterstützt.".to_owned())?;
    if vault.current_session() != session || session.is_none() {
        return Err(kern(mailkern::Error::Cancelled));
    }
    let t = now();
    let (data, contents) = tauri::async_runtime::spawn_blocking(move || {
        db.run(|c| backup::create(c, t)).map_err(kern)
    })
    .await
    .map_err(internal)??;
    // #179: Nach einer Sperre während des Schreibens bleibt keine Datei.
    let v = vault.clone();
    tauri::async_runtime::spawn_blocking(move || {
        mailkern::export::write_checked(&path, &data, || v.current_session() == session)
    })
    .await
    .map_err(internal)?
    .map_err(kern)?;
    Ok(BackupResult {
        done: true,
        contents: Some(contents),
    })
}

/// Stellt eine Sicherung wieder her; Datei wählt der Nutzer im Systemdialog.
#[tauri::command]
pub async fn backup_restore(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    secret: String,
) -> CmdResult<BackupResult> {
    let secret = Zeroizing::new(secret);
    // Eingabe vor dem Dialog prüfen (Format, nicht Richtigkeit).
    tresor::backup::normalize_secret(&secret).map_err(|e| e.to_string())?;
    let vault = state
        .vault()
        .ok_or_else(|| tresor::Error::Locked.to_string())?;
    let session = vault.current_session();
    let db = db(&state)?;
    let app2 = app.clone();
    let chosen = tauri::async_runtime::spawn_blocking(move || {
        app2.dialog()
            .file()
            .set_title("Sicherung öffnen")
            .add_filter("Sicherung", &[EXT])
            .blocking_pick_file()
    })
    .await
    .map_err(internal)?;
    let Some(chosen) = chosen else {
        return Ok(BackupResult {
            done: false,
            contents: None,
        });
    };
    let path = chosen
        .into_path()
        .map_err(|_| "Dieser Speicherort wird nicht unterstützt.".to_owned())?;
    let t = now();
    let contents = tauri::async_runtime::spawn_blocking(move || -> CmdResult<Contents> {
        let meta =
            std::fs::metadata(&path).map_err(|_| "Datei kann nicht gelesen werden.".to_owned())?;
        if !meta.is_file() || meta.len() > (tresor::backup::MAX_BACKUP + 1024) as u64 {
            return Err(kern(mailkern::Error::BackupFormat));
        }
        let data = Zeroizing::new(
            std::fs::read(&path).map_err(|_| "Datei kann nicht gelesen werden.".to_owned())?,
        );
        // Nach Dialog und Lesen: nur übernehmen, wenn dieselbe Sitzung
        // noch entsperrt ist.
        if vault.current_session() != session || session.is_none() {
            return Err(kern(mailkern::Error::Cancelled));
        }
        db.run(|c| backup::restore(c, &secret, &data, t))
            .map_err(kern)
    })
    .await
    .map_err(internal)??;
    crate::notify::refresh(&app);
    Ok(BackupResult {
        done: true,
        contents: Some(contents),
    })
}

/// „Master-Passwort vergessen“: Tresor endgültig löschen, zurück zur
/// Einrichtung. Nur mit dem Bestätigungswort.
#[tauri::command]
pub async fn vault_reset(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    confirm: String,
) -> CmdResult<()> {
    if confirm.trim() != RESET_WORD {
        return Err(format!("Zum Zurücksetzen bitte „{RESET_WORD}“ eingeben."));
    }
    if state.vault().is_none() {
        return Err(tresor::Error::NotFound.to_string());
    }
    let st = Arc::clone(&state);
    tauri::async_runtime::spawn_blocking(move || -> CmdResult<()> {
        st.lock_all();
        st.reset_vault().map_err(|e| e.to_string())
    })
    .await
    .map_err(internal)??;
    crate::notify::forget(&app);
    Ok(())
}
