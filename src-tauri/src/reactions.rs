//! Befehle für Reaktionen (#165, RFC 9078).
//!
//! Vertrauensgrenze: Die Oberfläche liefert nur Konto, Nachricht und ein
//! Emoji; der Kern nimmt nur Emoji aus der festen Auswahl an. Empfänger
//! (Antwortadresse), Betreff, Bezüge und Schutz ermittelt der Kern aus der
//! Originalnachricht – mit denselben Regeln wie bei einer Antwort
//! (Reaktion auf eine verschlüsselte Nachricht nur verschlüsselt).
//! `x-ms-reactions: disallow` verbietet die Reaktion. Gesendet wird über
//! den Postausgang; die eigene Reaktion gilt erst nach Annahme durch den
//! SMTP-Server. Dann wird die Originalnachricht wie bei einer Antwort als
//! beantwortet markiert (Pfeil in der Liste, #167).

use std::sync::Arc;

use mailkern::account;
use mailkern::openpgp::keystore;
use mailkern::reactions::{self, Reactions};
use mailkern::send::{self, Protection, ReactionDraft};
use mailkern::store::{self, Db, VaultDb};
use tauri::{AppHandle, State};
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

async fn permitted(raw: Option<Vec<u8>>) -> CmdResult<bool> {
    let Some(raw) = raw else { return Ok(false) };
    let raw = Zeroizing::new(raw);
    tauri::async_runtime::spawn_blocking(move || reactions::permitted(&raw))
        .await
        .map_err(|_| "Interner Fehler.".to_owned())
}

/// Reaktionen einer Nachricht und ob reagiert werden darf.
#[tauri::command]
pub async fn message_reactions(
    state: State<'_, Arc<AppState>>,
    account_id: String,
    message_id: i64,
) -> CmdResult<Reactions> {
    let db = db(&state)?;
    let items = db
        .run(|c| reactions::list(c, &account_id, message_id))
        .map_err(kern)?;
    let raw = db
        .run(|c| store::message_raw(c, &account_id, message_id))
        .map_err(kern)?;
    Ok(Reactions {
        allowed: permitted(raw).await?,
        items,
    })
}

/// Reagiert auf eine Nachricht. Gibt die Nummer des Sendeauftrags zurück.
#[tauri::command]
pub async fn react_to_message(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    account_id: String,
    message_id: i64,
    emoji: String,
) -> CmdResult<i64> {
    if !reactions::is_choice(&emoji) {
        return Err("Diese Reaktion ist nicht möglich.".into());
    }
    let db = db(&state)?;
    let acc = db.run(|c| account::get(c, &account_id)).map_err(kern)?;
    let raw = db
        .run(|c| store::message_raw(c, &acc.id, message_id))
        .map_err(kern)?;
    if !permitted(raw).await? {
        return Err("Auf diese Nachricht kann nicht reagiert werden.".into());
    }
    // Antwortadresse und Betreff (bei verschlüsselten Nachrichten aus dem
    // entschlüsselten Inhalt), Bezüge und Schutzpflicht wie bei einer Antwort.
    let info = crate::outbox::reply_info(state.clone(), acc.id.clone(), message_id).await?;
    let meta = crate::drafts::reply_meta(&db, &acc.id, message_id)?;
    let target = meta
        .in_reply_to
        .clone()
        .ok_or("Auf diese Nachricht kann nicht reagiert werden.")?;
    let emails = send::recipient_emails(&info.reply_to);
    let keys = db
        .run(|c| send::keyset(c, &acc.id, &emails, keystore::now()))
        .map_err(kern)?;
    // Verschlüsseln, wenn eigener und Empfängerschlüssel vorhanden sind;
    // Reaktionen auf verschlüsselte Nachrichten nur verschlüsselt.
    let can_encrypt =
        keys.own.encrypt.is_some() && keys.recipients.iter().all(|(_, c)| c.is_some());
    let protection = Protection {
        encrypt: can_encrypt,
        sign: keys.own.signer.is_some(),
    };
    let d = ReactionDraft {
        to: info.reply_to,
        subject: info.subject,
        in_reply_to: target.clone(),
        references: meta.references,
        emoji: emoji.clone(),
    };
    let acc2 = acc.clone();
    let protected = meta.protected;
    let items = tauri::async_runtime::spawn_blocking(move || {
        send::compose_reaction(&acc2, d, protection, protected, &keys)
    })
    .await
    .map_err(|_| "Interner Fehler.".to_owned())?
    .map_err(kern)?;
    let ids = db
        .run(|c| reactions::enqueue(c, &acc.id, &items, &target, &emoji, message_id))
        .map_err(kern)?;
    crate::outbox::start_sending(&app, state.inner(), acc);
    ids.first()
        .copied()
        .ok_or_else(|| "Interner Fehler.".to_owned())
}
