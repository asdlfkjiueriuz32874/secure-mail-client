//! Befehle für Schreiben, Antworten und Postausgang.
//!
//! Vertrauensgrenze: Entwurf aus der Oberfläche → Kern (alle Felder werden in
//! `mailkern::send::build` geprüft). Gesendet wird nur im entsperrten Zustand;
//! eine Sperre bricht den Versand ab, der Eintrag wird beim nächsten
//! Entsperren als „unklar“ markiert und nie automatisch wiederholt.

use std::sync::Arc;

use mailkern::account::{self, Account};
use mailkern::credentials::{CredentialKey, Service};
use mailkern::imap;
use mailkern::mime::{self, ReplyInfo};
use mailkern::send::{self, Draft, OutboxItem};
use mailkern::store::{self, Db, VaultDb};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State};
use zeroize::Zeroizing;

use crate::{AppState, CmdResult};

/// Ereignis an die Oberfläche: Postausgang hat sich geändert.
pub const EVENT_OUTBOX: &str = "postausgang";

fn kern(e: mailkern::Error) -> String {
    e.to_string()
}

fn db(state: &AppState) -> CmdResult<VaultDb> {
    state
        .vault()
        .and_then(VaultDb::new)
        .ok_or_else(|| tresor::Error::Locked.to_string())
}

fn password(state: &AppState, acc: &Account, svc: Service) -> CmdResult<Zeroizing<String>> {
    state
        .creds
        .load(&CredentialKey::new(acc, svc))
        .map_err(kern)?
        .ok_or_else(|| kern(mailkern::Error::MissingCredentials))
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct OutboxEvent {
    account_id: String,
}

/// Sendet alle wartenden Einträge eines Kontos und legt fehlende Kopien in
/// „Gesendet“ ab.
pub(crate) async fn process(app: &AppHandle, state: &AppState, account_id: &str) -> CmdResult<()> {
    let db = db(state)?;
    let acc = db.run(|c| account::get(c, account_id)).map_err(kern)?;
    let ids = db.run(|c| send::queued(c, &acc.id)).map_err(kern)?;
    let emit = || {
        let _ = app.emit(
            EVENT_OUTBOX,
            OutboxEvent {
                account_id: acc.id.clone(),
            },
        );
    };
    if !ids.is_empty() {
        let smtp_pw = password(state, &acc, Service::Smtp)?;
        for id in ids {
            let r = crate::cancellable(state, send::deliver(&db, &acc, &smtp_pw, &state.trust, id))
                .await;
            emit();
            r?;
        }
    }
    let missing = db.run(|c| send::missing_copies(c, &acc.id)).map_err(kern)?;
    if !missing.is_empty() {
        let imap_pw = password(state, &acc, Service::Imap)?;
        crate::cancellable(state, async {
            let mut s = imap::connect(&acc.imap, &acc.username, &imap_pw, &state.trust).await?;
            let r = send::store_sent_copies(&db, &mut s, &acc.id).await;
            let _ = s.logout().await;
            r
        })
        .await?;
        emit();
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DraftInput {
    to: Vec<String>,
    cc: Vec<String>,
    bcc: Vec<String>,
    subject: String,
    body: String,
    in_reply_to: Option<String>,
    references: Vec<String>,
}

#[tauri::command]
pub async fn send_message(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    account_id: String,
    draft: DraftInput,
) -> CmdResult<i64> {
    let db = db(&state)?;
    let acc = db.run(|c| account::get(c, &account_id)).map_err(kern)?;
    let out = send::build(
        &acc,
        Draft {
            to: draft.to,
            cc: draft.cc,
            bcc: draft.bcc,
            subject: draft.subject,
            body: draft.body,
            in_reply_to: draft.in_reply_to,
            references: draft.references,
        },
    )
    .map_err(kern)?;
    let id = db.run(|c| send::enqueue(c, &acc.id, &out)).map_err(kern)?;
    let st = Arc::clone(&state);
    let app2 = app.clone();
    tauri::async_runtime::spawn(async move {
        let _ = process(&app2, &st, &acc.id).await;
    });
    let _ = app.emit(EVENT_OUTBOX, OutboxEvent { account_id });
    Ok(id)
}

#[tauri::command]
pub fn list_outbox(
    state: State<'_, Arc<AppState>>,
    account_id: String,
) -> CmdResult<Vec<OutboxItem>> {
    db(&state)?
        .run(|c| send::list(c, &account_id))
        .map_err(kern)
}

/// Erneut senden nach ausdrücklicher Bestätigung in der Oberfläche.
#[tauri::command]
pub async fn resend_outbox(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    account_id: String,
    id: i64,
) -> CmdResult<()> {
    db(&state)?
        .run(|c| send::requeue(c, &account_id, id))
        .map_err(kern)?;
    process(&app, &state, &account_id).await
}

#[tauri::command]
pub fn discard_outbox(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    account_id: String,
    id: i64,
) -> CmdResult<()> {
    db(&state)?
        .run(|c| send::discard(c, &account_id, id))
        .map_err(kern)?;
    let _ = app.emit(EVENT_OUTBOX, OutboxEvent { account_id });
    Ok(())
}

#[tauri::command]
pub async fn reply_info(
    state: State<'_, Arc<AppState>>,
    account_id: String,
    message_id: i64,
) -> CmdResult<ReplyInfo> {
    let raw = db(&state)?
        .run(|c| store::message_raw(c, &account_id, message_id))
        .map_err(kern)?
        .ok_or_else(|| kern(mailkern::Error::MessageTooLarge))?;
    tauri::async_runtime::spawn_blocking(move || mime::reply_info(&raw))
        .await
        .map_err(|_| "Interner Fehler.".to_owned())?
        .map_err(kern)
}

/// Nach dem Entsperren: unterbrochene Sendevorgänge als unklar markieren.
pub(crate) fn recover(state: &AppState) {
    if let Ok(db) = db(state) {
        let _ = db.run(|c| send::recover_interrupted(c));
    }
}
