//! Anhänge speichern (Klartextkopie auf ausdrückliche Anweisung).
//!
//! Entscheidung des Inhabers (AGENTS.md Abschn. 8): kein Virenscanner;
//! Anhänge nur nach ausdrücklicher Bestätigung. Die Oberfläche fragt vorher
//! nach und weist auf die ungeprüfte Klartextkopie hin. Den Zielpfad wählt
//! der Nutzer im Systemdialog, den der Kern öffnet; die Oberfläche kann
//! keinen Pfad vorgeben.
//! Sicherer Fehlerzustand: Wird während des Dialogs gesperrt, wird nichts
//! geschrieben.
//!
//! Öffnen im Standardprogramm (#153, Entscheidung des Inhabers 2026-12-09):
//! nach Bestätigung in der Oberfläche; Kopie im App-Ordner `open_dir`
//! (Regeln in `mailkern::viewer`), gelöscht beim Sperren, Beenden und Start.

use std::sync::Arc;

use mailkern::store::VaultDb;
use mailkern::{export, mime};
use serde::Serialize;
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;

use crate::{AppState, CmdResult};

fn kern(e: mailkern::Error) -> String {
    e.to_string()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportResult {
    /// `false`: im Dialog abgebrochen.
    saved: bool,
    path: Option<String>,
}

#[tauri::command]
pub async fn export_attachment(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    account_id: String,
    message_id: i64,
    index: usize,
) -> CmdResult<ExportResult> {
    let vault = state
        .vault()
        .ok_or_else(|| tresor::Error::Locked.to_string())?;
    let db = VaultDb::new(vault.clone()).ok_or_else(|| tresor::Error::Locked.to_string())?;
    let session = vault.current_session();
    // Bei verschlüsselten Nachrichten stammen Anhänge aus dem Klartext,
    // der nur für diesen Vorgang im Arbeitsspeicher entsteht.
    let opened = crate::mail::open_message(&db, &account_id, message_id)
        .await?
        .ok_or_else(|| kern(mailkern::Error::MessageTooLarge))??;
    if opened.crypto.decrypt_error.is_some() {
        return Err(kern(mailkern::Error::Decryption));
    }
    let content = opened.content;
    let att = tauri::async_runtime::spawn_blocking(move || mime::attachment(&content, index))
        .await
        .map_err(|_| "Interner Fehler.".to_owned())?
        .map_err(kern)?;

    // Systemdialog im Kern; Name nur als bereinigter Vorschlag.
    let name = att.name.clone();
    let app2 = app.clone();
    let chosen = tauri::async_runtime::spawn_blocking(move || {
        let mut d = app2
            .dialog()
            .file()
            .set_file_name(&name)
            .set_title("Anhang speichern");
        if let Ok(dl) = tauri::Manager::path(&app2).download_dir() {
            d = d.set_directory(dl);
        }
        d.blocking_save_file()
    })
    .await
    .map_err(|_| "Interner Fehler.".to_owned())?;

    let Some(chosen) = chosen else {
        return Ok(ExportResult {
            saved: false,
            path: None,
        });
    };
    let path = chosen
        .into_path()
        .map_err(|_| "Dieser Speicherort wird nicht unterstützt.".to_owned())?;

    // Nach dem Dialog: nur schreiben, wenn dieselbe Sitzung noch entsperrt ist.
    if vault.current_session() != session || session.is_none() {
        return Err(kern(mailkern::Error::Cancelled));
    }
    let shown = path.display().to_string();
    // #179: Nach einer Sperre während des Schreibens bleibt keine Datei.
    let v = vault.clone();
    tauri::async_runtime::spawn_blocking(move || {
        export::write_checked(&path, &att.data, || v.current_session() == session)
    })
    .await
    .map_err(|_| "Interner Fehler.".to_owned())?
    .map_err(kern)?;
    Ok(ExportResult {
        saved: true,
        path: Some(shown),
    })
}

/// Ordner für geöffnete Anhänge neben dem Tresor. Unter macOS mit Endung
/// `.noindex` (Spotlight indiziert ihn nie).
pub(crate) fn open_dir(data: &std::path::Path) -> std::path::PathBuf {
    if cfg!(target_os = "macos") {
        data.join("geoeffnet.noindex")
    } else {
        data.join("geoeffnet")
    }
}

/// Öffnet einen Anhang im Standardprogramm des Systems (#153). Die
/// Oberfläche fragt vorher ausdrücklich nach. Nur erlaubte Dateitypen;
/// Pfad und Name bestimmt der Kern.
#[tauri::command]
pub async fn open_attachment(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    account_id: String,
    message_id: i64,
    index: usize,
) -> CmdResult<()> {
    use tauri_plugin_opener::OpenerExt;
    let vault = state
        .vault()
        .ok_or_else(|| tresor::Error::Locked.to_string())?;
    let db = VaultDb::new(vault.clone()).ok_or_else(|| tresor::Error::Locked.to_string())?;
    let session = vault.current_session();
    let opened = crate::mail::open_message(&db, &account_id, message_id)
        .await?
        .ok_or_else(|| kern(mailkern::Error::MessageTooLarge))??;
    if opened.crypto.decrypt_error.is_some() {
        return Err(kern(mailkern::Error::Decryption));
    }
    let content = opened.content;
    let att = tauri::async_runtime::spawn_blocking(move || mime::attachment(&content, index))
        .await
        .map_err(|_| "Interner Fehler.".to_owned())?
        .map_err(kern)?;
    // Nur in derselben, noch entsperrten Sitzung schreiben.
    if vault.current_session() != session || session.is_none() {
        return Err(kern(mailkern::Error::Cancelled));
    }
    let dir = state.open_dir.clone();
    let path = tauri::async_runtime::spawn_blocking(move || {
        mailkern::viewer::write_copy(&dir, &att.name, &att.mime, &att.data)
    })
    .await
    .map_err(|_| "Interner Fehler.".to_owned())?
    .map_err(kern)?;
    // Wurde inzwischen gesperrt, hat die Sperre den Ordner geleert oder
    // leert ihn gleich: dann nicht mehr öffnen. #179: Prüfen und Übergabe
    // an das Standardprogramm unter dem Verbindungs-Mutex, damit keine
    // Sperre dazwischenfällt.
    let opened = session.ok_or(tresor::Error::Locked).and_then(|s| {
        vault.while_session(s, || {
            app.opener().open_path(path.to_string_lossy(), None::<&str>)
        })
    });
    match opened {
        Ok(r) => r.map_err(|_| "Kein Programm zum Öffnen dieses Anhangs gefunden.".to_owned()),
        Err(_) => {
            let _ = std::fs::remove_file(&path);
            Err(kern(mailkern::Error::Cancelled))
        }
    }
}
