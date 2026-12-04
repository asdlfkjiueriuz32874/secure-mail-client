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
    draft: DraftFields,
) -> CmdResult<i64> {
    let db = db(&state)?;
    let acc = db.run(|c| account::get(c, &account_id)).map_err(kern)?;
    let data = DraftData::from(draft);
    match id {
        Some(id) => {
            db.run(|c| drafts::update(c, &acc.id, id, &data))
                .map_err(kern)?;
            Ok(id)
        }
        None => {
            let meta = match (reply_to, forward_of) {
                (Some(mid), _) => reply_meta(&db, &acc.id, mid)?,
                (None, Some(mid)) => forward_meta(&db, &acc.id, mid)?,
                (None, None) => ReplyMeta::default(),
            };
            db.run(|c| drafts::insert(c, &acc.id, &data, &meta))
                .map_err(kern)
        }
    }
}

#[tauri::command]
pub fn delete_draft(state: State<'_, Arc<AppState>>, account_id: String, id: i64) -> CmdResult<()> {
    db(&state)?
        .run(|c| drafts::delete(c, &account_id, id))
        .map_err(kern)
}
