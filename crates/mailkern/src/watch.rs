//! Überwachung des Posteingangs auf neue Nachrichten (IMAP IDLE, RFC 2177;
//! ohne IDLE: STATUS-Abfrage im Minutentakt).
//!
//! Der Posteingang wird nur lesend geöffnet (EXAMINE); es werden keine
//! Nachrichten geladen, keine Markierungen geändert und nichts gespeichert.
//! Gemeldet wird nur „es ist etwas Neues da“.

use std::time::Duration;

use async_imap::extensions::idle::IdleResponse;
use async_imap::imap_proto::{MailboxDatum, Response};
use async_imap::types::UnsolicitedResponse;
use tokio::sync::watch;

use crate::account::Server;
use crate::error::{Error, Result};
use crate::imap;
use crate::tls::Trust;

/// IDLE höchstens so lange, dann neu beginnen (RFC 2177: unter 29 Minuten).
pub const IDLE_RENEW: Duration = Duration::from_secs(25 * 60);
/// Abfragetakt für Server ohne IDLE.
pub const POLL: Duration = Duration::from_secs(60);

/// Zu überwachender Posteingang.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub account_id: String,
    pub name: String,
    pub imap: Server,
    pub username: String,
    pub inbox: String,
}

/// Überwacht den Posteingang, bis `stop` auf `true` wechselt (dann `Ok`).
/// `on_new` wird bei jeder neu eingetroffenen Nachricht aufgerufen.
pub async fn watch_inbox(
    t: &Target,
    password: &str,
    trust: &Trust,
    poll_every: Duration,
    mut on_new: impl FnMut(),
    mut stop: watch::Receiver<bool>,
) -> Result<()> {
    let mut session = imap::connect(&t.imap, &t.username, password, trust).await?;
    let idle = session
        .capabilities()
        .await
        .map_err(|_| Error::Protocol)?
        .has_str("IDLE");
    if !idle {
        return poll(session, t, poll_every, on_new, stop).await;
    }
    let mut known = session
        .examine(&t.inbox)
        .await
        .map_err(|_| Error::Protocol)?
        .exists;
    loop {
        if *stop.borrow() {
            let _ = session.logout().await;
            return Ok(());
        }
        let mut handle = session.idle();
        handle.init().await.map_err(|_| Error::Protocol)?;
        let (wait, interrupt) = handle.wait_with_timeout(IDLE_RENEW);
        let result = tokio::select! {
            r = wait => Some(r),
            _ = stop.changed() => None,
        };
        drop(interrupt);
        match result {
            Some(Ok(IdleResponse::NewData(data))) => match data.parsed() {
                Response::MailboxData(MailboxDatum::Exists(n)) => {
                    if *n > known {
                        on_new();
                    }
                    known = *n;
                }
                Response::Expunge(_) => known = known.saturating_sub(1),
                _ => {}
            },
            Some(Ok(_)) | None => {}
            Some(Err(_)) => return Err(Error::Connect),
        }
        session = handle.done().await.map_err(|_| Error::Connect)?;
        // Zwischen DONE und dem nächsten IDLE eingetroffene Nachrichten:
        // NOOP lässt den Server sie melden; gemeldete EXISTS/EXPUNGE landen
        // im Kanal für unaufgeforderte Antworten und werden hier ausgewertet
        // (sonst ginge eine Meldung in diesem Zeitfenster verloren).
        session.noop().await.map_err(|_| Error::Connect)?;
        while let Ok(r) = session.unsolicited_responses.try_recv() {
            match r {
                UnsolicitedResponse::Exists(n) => {
                    if n > known {
                        on_new();
                    }
                    known = n;
                }
                UnsolicitedResponse::Expunge(_) => known = known.saturating_sub(1),
                _ => {}
            }
        }
    }
}

async fn poll(
    mut session: imap::ImapSession,
    t: &Target,
    every: Duration,
    mut on_new: impl FnMut(),
    mut stop: watch::Receiver<bool>,
) -> Result<()> {
    let next = |m: async_imap::types::Mailbox| m.uid_next.unwrap_or(0);
    let mut known = next(
        session
            .status(&t.inbox, "(UIDNEXT MESSAGES)")
            .await
            .map_err(|_| Error::Protocol)?,
    );
    loop {
        tokio::select! {
            _ = tokio::time::sleep(every) => {}
            _ = stop.changed() => {}
        }
        if *stop.borrow() {
            let _ = session.logout().await;
            return Ok(());
        }
        let n = next(
            session
                .status(&t.inbox, "(UIDNEXT MESSAGES)")
                .await
                .map_err(|_| Error::Connect)?,
        );
        if n > known {
            on_new();
        }
        known = n;
    }
}
