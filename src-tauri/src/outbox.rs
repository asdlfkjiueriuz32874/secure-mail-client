//! Befehle für Schreiben, Antworten und Postausgang.
//!
//! Vertrauensgrenze: Entwurf aus der Oberfläche → Kern (alle Felder werden in
//! `mailkern::send::compose` geprüft). Schlüssel wählt der Kern aus dem
//! Tresor, nie die Oberfläche. Bei einer Antwort bestimmt der Kern aus der
//! Originalnachricht, ob sie verschlüsselt war, und setzt die Bezüge selbst.
//! Gesendet wird nur im entsperrten Zustand; eine Sperre bricht den Versand
//! ab, der Eintrag wird beim nächsten Entsperren als „unklar“ markiert und nie
//! automatisch wiederholt.

use std::sync::Arc;

use mailkern::account::{self, Account};
use mailkern::credentials::{CredentialKey, Service};
use mailkern::drafts::{self, ReplyMeta};
use mailkern::imap;
use mailkern::mime::ReplyInfo;
use mailkern::openpgp::{keystore, pgpmime};
use mailkern::send::{self, Draft, KeyCheck, OutboxItem, Protection};
use mailkern::store::{self, Db, VaultDb};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State};
use zeroize::Zeroizing;

use crate::{AppState, CmdResult};

/// Ereignis an die Oberfläche: Postausgang hat sich geändert.
pub const EVENT_OUTBOX: &str = "postausgang";
/// Der Server hat eine Nachricht abgelehnt (#152: Meldung in der
/// Oberfläche, z. B. wenn er die Absenderadresse nicht annimmt).
pub const EVENT_REJECTED: &str = "versand-abgelehnt";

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

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct RejectedEvent {
    account_id: String,
    account_name: String,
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
            if matches!(r, Ok(send::Status::Accepted)) {
                // Eigene Reaktion (#165) erst nach Annahme vermerken.
                let _ = db.run(|c| mailkern::reactions::apply_accepted(c, &acc.id, id));
            }
            emit();
            if matches!(r, Ok(send::Status::Accepted)) {
                // Original ist markiert (beim Senden); Markierung an den
                // Server des Kontos der Originalnachricht (#152).
                if let Ok(Some(home)) = db.run(|c| send::apply_mark(c, &acc.id, id)) {
                    crate::mail::sync_soon(app, &home);
                }
            }
            if matches!(r, Ok(send::Status::Rejected)) {
                let _ = app.emit(
                    EVENT_REJECTED,
                    RejectedEvent {
                        account_id: acc.id.clone(),
                        account_name: acc.name.clone(),
                    },
                );
            }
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
    /// Lokale Nachricht, auf die geantwortet wird.
    reply_to: Option<i64>,
    /// Gespeicherter Entwurf; wird nach dem Ablegen im Postausgang entfernt.
    draft_id: Option<i64>,
    encrypt: bool,
    sign: bool,
    /// HTML aus dem Editor (`null`: Nur Text). Der Kern bereinigt es und
    /// erzeugt daraus die Textfassung.
    #[serde(default)]
    html: Option<String>,
    /// Weitergeleitete lokale Nachricht.
    #[serde(default)]
    forward_of: Option<i64>,
    /// Anhänge der weitergeleiteten Nachricht mitsenden.
    #[serde(default)]
    forward_attachments: bool,
    /// Im Tresor abgelegte Anhänge des Schreibfensters (`pick_attachments`).
    #[serde(default)]
    attachment_ids: Vec<i64>,
    /// Gewählter Absender (#152): Konto und Adresse (Hauptadresse oder
    /// Alias). Ohne Angabe: Hauptadresse des Kontos des Schreibfensters.
    /// Der Kern prüft, dass die Adresse zu diesem Konto gehört.
    #[serde(default)]
    from_account: Option<String>,
    #[serde(default)]
    from_email: Option<String>,
}

/// Schlüsselstatus für das Schreibfenster.
#[tauri::command]
pub fn check_recipients(
    state: State<'_, Arc<AppState>>,
    account_id: String,
    addresses: Vec<String>,
) -> CmdResult<KeyCheck> {
    let db = db(&state)?;
    let acc = db.run(|c| account::get(c, &account_id)).map_err(kern)?;
    db.run(|c| send::check_keys(c, &acc.id, &addresses, keystore::now()))
        .map_err(kern)
}

#[tauri::command]
pub async fn send_message(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    account_id: String,
    draft: DraftInput,
) -> CmdResult<i64> {
    let db = db(&state)?;
    // Konto des Schreibfensters: Entwurf, Anhänge und Bezug (Antwort,
    // Weiterleitung) gehören zu ihm.
    let acc = db.run(|c| account::get(c, &account_id)).map_err(kern)?;
    // Sendendes Konto mit gewählter Absenderadresse (#152).
    let from_account = draft.from_account.clone().unwrap_or_else(|| acc.id.clone());
    let from_email = draft
        .from_email
        .clone()
        .unwrap_or_else(|| acc.email.clone());
    let (sender, is_alias) = db
        .run(|c| mailkern::aliases::resolve(c, &from_account, &from_email))
        .map_err(kern)?;

    // Bezug und Schutzpflicht ermittelt der Kern: aus dem gespeicherten
    // Entwurf (beim Anlegen festgelegt) oder aus der Originalnachricht.
    let meta = match draft.draft_id {
        Some(id) => db.run(|c| drafts::get(c, &acc.id, id)).map_err(kern)?.meta,
        None => ReplyMeta::default(),
    };
    let meta = match (
        meta.reply_to,
        meta.forward_of,
        draft.reply_to,
        draft.forward_of,
    ) {
        (None, None, Some(mid), _) if !meta.protected => {
            crate::drafts::reply_meta(&db, &acc.id, mid)?
        }
        (None, None, None, Some(mid)) if !meta.protected => {
            crate::drafts::forward_meta(&db, &acc.id, mid)?
        }
        _ => meta,
    };
    // Weiterleiten: Anhänge holt der Kern aus der Originalnachricht (bei
    // verschlüsselten aus dem Klartext, nur im Arbeitsspeicher). Die
    // Oberfläche liefert nie Anhangsdaten.
    let mut attachments = match meta.forward_of {
        Some(mid) if draft.forward_attachments => forward_attachments(&db, &acc.id, mid).await?,
        _ => Vec::new(),
    };
    // Eigene Anhänge lädt der Kern aus dem Tresor (nur dieses Kontos).
    let own_ids = draft.attachment_ids.clone();
    attachments.extend(
        db.run(|c| mailkern::drafts::load_attachments(c, &acc.id, &own_ids))
            .map_err(kern)?,
    );
    // #152: Original nach dem Versand als beantwortet/weitergeleitet markieren.
    let mark = match (meta.reply_to, meta.forward_of) {
        (Some(mid), _) => Some((mid, send::Mark::Answered)),
        (None, Some(mid)) => Some((mid, send::Mark::Forwarded)),
        _ => None,
    };
    let (in_reply_to, references, protected_reply) =
        (meta.in_reply_to, meta.references, meta.protected);

    let all: Vec<String> = draft
        .to
        .iter()
        .chain(&draft.cc)
        .chain(&draft.bcc)
        .cloned()
        .collect();
    let emails = send::recipient_emails(&all);
    // Eigener Schlüssel (Signatur, Kopie für sich selbst) vom sendenden
    // Konto. Autocrypt nur für die Hauptadresse: Die Kennung des eigenen
    // Schlüssels ist die Kontoadresse, nicht der Alias.
    let mut keys = db
        .run(|c| send::keyset(c, &sender.id, &emails, keystore::now()))
        .map_err(kern)?;
    if is_alias {
        keys.autocrypt = false;
    }
    let protection = Protection {
        encrypt: draft.encrypt,
        sign: draft.sign,
    };
    let d = Draft {
        to: draft.to,
        cc: draft.cc,
        bcc: draft.bcc,
        subject: draft.subject,
        body: draft.body,
        in_reply_to,
        references,
        calendar: None,
        html: draft.html,
        attachments,
    };
    let from = sender.clone();
    let items = tauri::async_runtime::spawn_blocking(move || {
        send::compose(&from, d, protection, protected_reply, &keys)
    })
    .await
    .map_err(|_| "Interner Fehler.".to_owned())?
    .map_err(kern)?;
    // Das sendende Konto bekommt den Konto-Datensatz mit Hauptadresse
    // zurück (Anmeldung, Postausgang, „Gesendet“).
    let send_acc = db.run(|c| account::get(c, &sender.id)).map_err(kern)?;
    // #193: Herkunft vor dem Ablegen merken (der Entwurf wird dabei entfernt).
    let origin = match draft.draft_id {
        Some(d) => db
            .run(|c| mailkern::server_drafts::link(c, &acc.id, d))
            .map_err(kern)?
            .map(|l| l.origin),
        None => None,
    };
    let id = queue_and_send(
        &app,
        &state,
        &db,
        send_acc,
        &items,
        draft.draft_id.map(|d| (acc.id.as_str(), d)),
        mark,
    )?;
    let _ = db.run(|c| {
        mailkern::aliases::set_last_sender(
            c,
            &mailkern::aliases::LastSender {
                account_id: sender.id.clone(),
                email: sender.email.clone(),
            },
        )
    });
    // #193: Die versendete Server-Fassung in den Papierkorb (im Hintergrund;
    // ein Fehler hier darf den Versand nicht als gescheitert melden).
    if let Some(o) = origin
        && let Ok(folders) = db.run(|c| mailkern::server_drafts::discard_original(c, &acc.id, &o))
        && !folders.is_empty()
    {
        crate::mail::sync_folders_soon(&app, &acc.id, folders);
    }
    // Abgelegte Anhänge werden nicht mehr gebraucht (Nachricht liegt im Postausgang).
    let _ = db.run(|c| mailkern::drafts::remove_attachments(c, &acc.id, &own_ids));
    Ok(id)
}

/// Legt gebaute Nachrichten im Postausgang ab (alles oder nichts; ein
/// Entwurf wird dabei entfernt) und stößt den Versand im Hintergrund an.
/// Gibt die ID des ersten Eintrags zurück.
pub(crate) fn queue_and_send(
    app: &AppHandle,
    state: &Arc<AppState>,
    db: &VaultDb,
    acc: Account,
    items: &[send::Outgoing],
    draft: Option<(&str, i64)>,
    mark: Option<(i64, send::Mark)>,
) -> CmdResult<i64> {
    let ids = db
        .run(|c| send::enqueue_with_draft(c, &acc.id, items, draft, mark))
        .map_err(kern)?;
    start_sending(app, state, acc);
    ids.first()
        .copied()
        .ok_or_else(|| "Interner Fehler.".to_owned())
}

/// Stößt den Versand des Kontos im Hintergrund an und meldet den
/// geänderten Postausgang.
pub(crate) fn start_sending(app: &AppHandle, state: &Arc<AppState>, acc: Account) {
    let st = Arc::clone(state);
    let app2 = app.clone();
    let account_id = acc.id.clone();
    tauri::async_runtime::spawn(async move {
        let _ = process(&app2, &st, &acc.id).await;
        // „Gesendet“ und Postausgang aktuell halten.
        crate::mail::sync_soon(&app2, &acc.id);
    });
    let _ = app.emit(EVENT_OUTBOX, OutboxEvent { account_id });
}

#[tauri::command]
pub fn list_outbox(
    state: State<'_, Arc<AppState>>,
    account_id: String,
) -> CmdResult<Vec<OutboxItem>> {
    db(&state)?
        .run(|c| send::list_open(c, &account_id))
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

/// Antwortvorlage. Bei verschlüsselten Nachrichten stammen Betreff und Zitat
/// aus dem entschlüsselten Inhalt; die Vorlage trägt dann `encrypted`.
#[tauri::command]
pub async fn reply_info(
    state: State<'_, Arc<AppState>>,
    account_id: String,
    message_id: i64,
) -> CmdResult<ReplyInfo> {
    let db = db(&state)?;
    let raw = db
        .run(|c| store::message_raw(c, &account_id, message_id))
        .map_err(kern)?
        .ok_or_else(|| kern(mailkern::Error::MessageTooLarge))?;
    let secrets = db
        .run(|c| keystore::secret_keys(c, &account_id))
        .map_err(kern)?;
    let publics = db.run(|c| keystore::public_keys(c)).map_err(kern)?;
    let raw = Zeroizing::new(raw);
    crate::mail::blocking_in_session(&db, move || pgpmime::reply_info(&raw, &secrets, &publics))
        .await
}

async fn forward_attachments(
    db: &VaultDb,
    account_id: &str,
    message_id: i64,
) -> CmdResult<Vec<mailkern::mime::Attachment>> {
    let raw = db
        .run(|c| store::message_raw(c, account_id, message_id))
        .map_err(kern)?
        .ok_or(
            "Die weitergeleitete Nachricht ist nicht mehr vorhanden. Bitte ohne Anhänge senden.",
        )?;
    let secrets = db
        .run(|c| keystore::secret_keys(c, account_id))
        .map_err(kern)?;
    let publics = db.run(|c| keystore::public_keys(c)).map_err(kern)?;
    let raw = Zeroizing::new(raw);
    crate::mail::blocking_in_session(db, move || {
        pgpmime::forward_attachments(&raw, &secrets, &publics)
    })
    .await
}

/// Vorlage zum Weiterleiten (Betreff „WG: …“, Kopfangaben und Text als
/// Zitat, Anhangliste). Bei verschlüsselten Nachrichten aus dem
/// entschlüsselten Inhalt; die Vorlage trägt dann `encrypted`.
#[tauri::command]
pub async fn forward_info(
    state: State<'_, Arc<AppState>>,
    account_id: String,
    message_id: i64,
) -> CmdResult<pgpmime::ForwardInfo> {
    let db = db(&state)?;
    let raw = db
        .run(|c| store::message_raw(c, &account_id, message_id))
        .map_err(kern)?
        .ok_or_else(|| kern(mailkern::Error::MessageTooLarge))?;
    let secrets = db
        .run(|c| keystore::secret_keys(c, &account_id))
        .map_err(kern)?;
    let publics = db.run(|c| keystore::public_keys(c)).map_err(kern)?;
    let raw = Zeroizing::new(raw);
    crate::mail::blocking_in_session(&db, move || pgpmime::forward_info(&raw, &secrets, &publics))
        .await
}

/// Nach dem Entsperren: unterbrochene Sendevorgänge als unklar markieren.
pub(crate) fn recover(state: &AppState) {
    if let Ok(db) = db(state) {
        let _ = db.run(|c| send::recover_interrupted(c));
    }
}
