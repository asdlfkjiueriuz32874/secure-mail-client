//! Befehle für Entwürfe (lokal im Tresor).
//!
//! Vertrauensgrenze: Inhalte aus der Oberfläche werden im Kern begrenzt
//! (`mailkern::drafts`). Den Antwortbezug und die Schutzpflicht ermittelt der
//! Kern beim Anlegen aus der Originalnachricht; die Oberfläche kann sie
//! später nicht ändern. Jeder Befehl nennt das Konto.

use std::sync::Arc;

use mailkern::account;
use mailkern::drafts::{self, DraftData, DraftSummary, ReplyMeta, StoredDraft};
use mailkern::store::{self, Db, VaultDb};
use serde::Deserialize;
use tauri::State;
use zeroize::Zeroizing;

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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DraftFields {
    to: String,
    cc: String,
    bcc: String,
    subject: String,
    body: String,
    encrypt: bool,
    sign: bool,
    /// HTML aus dem Editor; fehlt oder `null` bei „Nur Text“.
    #[serde(default)]
    html: Option<String>,
}

impl From<DraftFields> for DraftData {
    fn from(f: DraftFields) -> Self {
        DraftData {
            to: f.to,
            cc: f.cc,
            bcc: f.bcc,
            subject: f.subject,
            body: f.body,
            encrypt: f.encrypt,
            sign: f.sign,
            html: f.html,
        }
    }
}

/// Bezug einer Weiterleitung aus einer lokalen Nachricht des Kontos.
pub(crate) fn forward_meta(
    db: &VaultDb,
    account_id: &str,
    message_id: i64,
) -> CmdResult<ReplyMeta> {
    let raw = db
        .run(|c| store::message_raw(c, account_id, message_id))
        .map_err(kern)?
        .ok_or_else(|| kern(mailkern::Error::NotFound))?;
    let raw = Zeroizing::new(raw);
    Ok(drafts::forward_meta(message_id, &raw))
}

/// Antwortbezug aus einer lokalen Nachricht des Kontos.
pub(crate) fn reply_meta(db: &VaultDb, account_id: &str, message_id: i64) -> CmdResult<ReplyMeta> {
    let raw = db
        .run(|c| store::message_raw(c, account_id, message_id))
        .map_err(kern)?
        .ok_or_else(|| kern(mailkern::Error::NotFound))?;
    let raw = Zeroizing::new(raw);
    drafts::reply_meta(message_id, &raw).map_err(kern)
}

#[tauri::command]
pub fn list_drafts(
    state: State<'_, Arc<AppState>>,
    account_id: String,
) -> CmdResult<Vec<DraftSummary>> {
    db(&state)?
        .run(|c| drafts::list(c, &account_id))
        .map_err(kern)
}

#[tauri::command]
pub fn open_draft(
    state: State<'_, Arc<AppState>>,
    account_id: String,
    id: i64,
) -> CmdResult<StoredDraft> {
    db(&state)?
        .run(|c| drafts::get(c, &account_id, id))
        .map_err(kern)
}

/// Speichert einen Entwurf. Ohne `id` wird er angelegt; `reply_to` zählt nur
/// beim Anlegen.
#[tauri::command]
pub fn save_draft(
    state: State<'_, Arc<AppState>>,
    account_id: String,
    id: Option<i64>,
    reply_to: Option<i64>,
    forward_of: Option<i64>,
    attachments: Option<Vec<i64>>,
    draft: DraftFields,
) -> CmdResult<i64> {
    let db = db(&state)?;
    let acc = db.run(|c| account::get(c, &account_id)).map_err(kern)?;
    let data = DraftData::from(draft);
    let id = match id {
        Some(id) => {
            db.run(|c| drafts::update(c, &acc.id, id, &data))
                .map_err(kern)?;
            id
        }
        None => {
            let meta = match (reply_to, forward_of) {
                (Some(mid), _) => reply_meta(&db, &acc.id, mid)?,
                (None, Some(mid)) => forward_meta(&db, &acc.id, mid)?,
                (None, None) => ReplyMeta::default(),
            };
            db.run(|c| drafts::insert(c, &acc.id, &data, &meta))
                .map_err(kern)?
        }
    };
    // Anhänge an den Entwurf binden (fremde Nummern bleiben unberührt).
    if let Some(ids) = attachments {
        db.run(|c| drafts::bind_attachments(c, &acc.id, id, &ids))
            .map_err(kern)?;
    }
    Ok(id)
}

/// Dateien anhängen: Der Kern öffnet den Systemdialog, liest die gewählten
/// Dateien (höchstens 20 MB je Datei) und legt sie im Tresor ab. Die
/// Oberfläche erhält nur Nummer, Name, Typ und Größe; Pfade bleiben im Kern.
/// Wird während des Dialogs gesperrt, wird nichts abgelegt.
#[tauri::command]
pub async fn pick_attachments(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    account_id: String,
) -> CmdResult<Vec<drafts::AttachmentRef>> {
    use tauri_plugin_dialog::DialogExt;
    let vault = state
        .vault()
        .ok_or_else(|| tresor::Error::Locked.to_string())?;
    let session = vault.current_session();
    let db = db(&state)?;
    let acc = db.run(|c| account::get(c, &account_id)).map_err(kern)?;
    let app2 = app.clone();
    let chosen = tauri::async_runtime::spawn_blocking(move || {
        app2.dialog()
            .file()
            .set_title("Dateien anhängen")
            .blocking_pick_files()
    })
    .await
    .map_err(|_| "Interner Fehler.".to_owned())?;
    let Some(files) = chosen else {
        return Ok(Vec::new());
    };
    if files.len() > drafts::MAX_COMPOSE_ATTACHMENTS {
        return Err("Zu viele Dateien auf einmal.".into());
    }
    let mut out = Vec::new();
    for f in files {
        let path = f
            .into_path()
            .map_err(|_| "Dieser Speicherort wird nicht unterstützt.".to_owned())?;
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let r = tauri::async_runtime::spawn_blocking(move || -> CmdResult<Zeroizing<Vec<u8>>> {
            let meta = std::fs::metadata(&path)
                .map_err(|_| "Datei kann nicht gelesen werden.".to_owned())?;
            if !meta.is_file() {
                return Err("Nur Dateien können angehängt werden.".into());
            }
            if meta.len() > mailkern::send::MAX_ATTACHMENTS as u64 {
                return Err("Anhang ist zu groß (höchstens 20 MB).".into());
            }
            std::fs::read(&path)
                .map(Zeroizing::new)
                .map_err(|_| "Datei kann nicht gelesen werden.".to_owned())
        })
        .await
        .map_err(|_| "Interner Fehler.".to_owned())?;
        let data = match r {
            Ok(d) => d,
            Err(e) => return Err(format!("{name}: {e}")),
        };
        // Nach dem Dialog: nur ablegen, wenn dieselbe Sitzung noch entsperrt ist.
        if vault.current_session() != session || session.is_none() {
            return Err(kern(mailkern::Error::Cancelled));
        }
        out.push(
            db.run(|c| drafts::add_attachment(c, &acc.id, &name, &data))
                .map_err(kern)?,
        );
    }
    Ok(out)
}

/// Anhang aus dem Schreibfenster entfernen.
#[tauri::command]
pub fn remove_attachment(
    state: State<'_, Arc<AppState>>,
    account_id: String,
    id: i64,
) -> CmdResult<()> {
    db(&state)?
        .run(|c| drafts::remove_attachments(c, &account_id, &[id]))
        .map_err(kern)
}

#[tauri::command]
pub fn delete_draft(state: State<'_, Arc<AppState>>, account_id: String, id: i64) -> CmdResult<()> {
    db(&state)?
        .run(|c| drafts::delete(c, &account_id, id))
        .map_err(kern)
}

/// Nach dem Entsperren: nicht gebundene Anhänge älter als einen Tag löschen.
pub(crate) fn purge_orphans(state: &AppState) {
    if let Ok(db) = db(state) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let _ = db.run(|c| drafts::purge_orphans(c, now, 86_400));
    }
}
