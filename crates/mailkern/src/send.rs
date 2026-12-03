//! Schreiben und Senden.
//!
//! Ablauf (Konzept Kap. 5):
//! 1. Nachricht bauen und im Postausgang des Tresors ablegen (`queued`).
//! 2. Versand nur im entsperrten Zustand: Eintrag beanspruchen (`sending`),
//!    Verbindung und Anmeldung prüfen, dann senden.
//!    - Server bestätigt → `accepted`.
//!    - Server lehnt mit Antwortcode ab → `rejected` (sicher nicht versandt).
//!    - Abbruch nach Beginn der Übertragung (Netz, Zeit, Sperre) → `unclear`.
//!      Kein automatisches Neusenden; nur der Nutzer kann erneut senden.
//!    - Fehler vor der Übertragung (Verbindung, TLS, Anmeldung) → zurück auf
//!      `queued` mit Fehlermeldung.
//! 3. Nach `accepted` wird die Kopie in „Gesendet“ abgelegt (`sent_copy`).
//!    Schlägt das fehl, wird nur die Kopie später nachgeholt.
//!
//! Bcc-Empfänger stehen nur im Umschlag, nicht in der Nachricht.

use lettre::address::Envelope;
use lettre::message::header::ContentType;
use lettre::message::{Mailbox, MessageBuilder};
use lettre::{Address, AsyncTransport};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

use crate::account::Account;
use crate::error::{Error, Result};
use crate::imap::ImapSession;
use crate::store::Db;
use crate::sync::imap_err;
use crate::tls::Trust;

pub const MAX_RECIPIENTS: usize = 100;
pub const MAX_SUBJECT_CHARS: usize = 500;
pub const MAX_BODY: usize = 5 * 1024 * 1024;

/// Entwurf aus der Oberfläche (fremde Eingabe an der Vertrauensgrenze).
#[derive(Clone, Debug, Default)]
pub struct Draft {
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub bcc: Vec<String>,
    pub subject: String,
    pub body: String,
    pub in_reply_to: Option<String>,
    pub references: Vec<String>,
}

fn mailbox(s: &str) -> Result<Mailbox> {
    let s = s.trim();
    if s.is_empty() || s.chars().any(char::is_control) {
        return Err(Error::InvalidInput("Empfängeradresse ist ungültig"));
    }
    s.parse::<Mailbox>()
        .map_err(|_| Error::InvalidInput("Empfängeradresse ist ungültig"))
}

fn message_id_token(s: &str) -> Result<String> {
    let s = s.trim();
    let ok = s.starts_with('<')
        && s.ends_with('>')
        && s.len() <= 998
        && s.is_ascii()
        && !s.chars().any(|c| c.is_ascii_control() || c == ' ');
    if ok {
        Ok(s.to_owned())
    } else {
        Err(Error::InvalidInput("Bezug auf Nachricht ist ungültig"))
    }
}

/// Gebaute Nachricht mit Umschlag.
#[derive(Clone, Debug)]
pub struct Outgoing {
    pub raw: Vec<u8>,
    pub env_from: String,
    pub env_to: Vec<String>,
    pub subject: String,
}

/// Baut die Nachricht. Prüft alle Eingaben.
pub fn build(account: &Account, d: Draft) -> Result<Outgoing> {
    let to: Vec<Mailbox> = d.to.iter().map(|s| mailbox(s)).collect::<Result<_>>()?;
    let cc: Vec<Mailbox> = d.cc.iter().map(|s| mailbox(s)).collect::<Result<_>>()?;
    let bcc: Vec<Mailbox> = d.bcc.iter().map(|s| mailbox(s)).collect::<Result<_>>()?;
    let count = to.len() + cc.len() + bcc.len();
    if count == 0 {
        return Err(Error::InvalidInput("Mindestens ein Empfänger ist nötig"));
    }
    if count > MAX_RECIPIENTS {
        return Err(Error::InvalidInput("Zu viele Empfänger"));
    }
    let subject = d.subject.trim().to_owned();
    if subject.chars().count() > MAX_SUBJECT_CHARS || subject.chars().any(char::is_control) {
        return Err(Error::InvalidInput(
            "Betreff ist zu lang oder enthält Steuerzeichen",
        ));
    }
    if d.body.len() > MAX_BODY {
        return Err(Error::InvalidInput("Text ist zu lang"));
    }
    let from: Mailbox = format!("{} <{}>", account.name, account.email)
        .parse()
        .or_else(|_| account.email.parse())
        .map_err(|_| Error::InvalidInput("Absenderadresse ist ungültig"))?;

    let mut b: MessageBuilder = lettre::Message::builder()
        .from(from.clone())
        .subject(subject.clone());
    for m in &to {
        b = b.to(m.clone());
    }
    for m in &cc {
        b = b.cc(m.clone());
    }
    if let Some(id) = &d.in_reply_to {
        b = b.in_reply_to(message_id_token(id)?);
    }
    let refs: Vec<String> = d
        .references
        .iter()
        .map(|r| message_id_token(r))
        .collect::<Result<_>>()?;
    if !refs.is_empty() {
        b = b.references(refs.join(" "));
    }

    let env_to: Vec<Address> = to
        .iter()
        .chain(&cc)
        .chain(&bcc)
        .map(|m| m.email.clone())
        .collect();
    let envelope = Envelope::new(Some(from.email.clone()), env_to.clone())
        .map_err(|_| Error::InvalidInput("Empfängeradresse ist ungültig"))?;
    // Bcc nur im Umschlag; Zeilenenden vereinheitlichen.
    let body = d.body.replace("\r\n", "\n");
    let msg = b
        .envelope(envelope)
        .header(ContentType::TEXT_PLAIN)
        .body(body)
        .map_err(|_| Error::InvalidInput("Nachricht kann nicht erstellt werden"))?;
    Ok(Outgoing {
        raw: msg.formatted(),
        env_from: from.email.to_string(),
        env_to: env_to.iter().map(Address::to_string).collect(),
        subject,
    })
}

// --------------------------------------------------------------- Postausgang

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    Queued,
    Sending,
    Accepted,
    Unclear,
    Rejected,
}

impl Status {
    fn as_str(self) -> &'static str {
        match self {
            Status::Queued => "queued",
            Status::Sending => "sending",
            Status::Accepted => "accepted",
            Status::Unclear => "unclear",
            Status::Rejected => "rejected",
        }
    }
    fn parse(s: &str) -> Status {
        match s {
            "queued" => Status::Queued,
            "sending" => Status::Sending,
            "accepted" => Status::Accepted,
            "rejected" => Status::Rejected,
            _ => Status::Unclear,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OutboxItem {
    pub id: i64,
    pub subject: String,
    pub recipients: usize,
    pub status: Status,
    pub sent_copy: bool,
    pub error: Option<String>,
    pub created: i64,
}

pub fn enqueue(conn: &Connection, account: &str, o: &Outgoing) -> Result<i64> {
    conn.execute(
        "INSERT INTO outbox (account_id, raw, env_from, env_to, subject, status)
         VALUES (?1, ?2, ?3, ?4, ?5, 'queued')",
        params![account, o.raw, o.env_from, o.env_to.join("\n"), o.subject],
    )?;
    Ok(conn.last_insert_rowid())
}

pub fn list(conn: &Connection, account: &str) -> Result<Vec<OutboxItem>> {
    let mut st = conn.prepare(
        "SELECT id, subject, env_to, status, sent_copy, error, created FROM outbox
         WHERE account_id = ?1 ORDER BY created DESC, id DESC",
    )?;
    let rows = st.query_map([account], |r| {
        let to: String = r.get(2)?;
        let status: String = r.get(3)?;
        Ok(OutboxItem {
            id: r.get(0)?,
            subject: r.get(1)?,
            recipients: to.lines().count(),
            status: Status::parse(&status),
            sent_copy: r.get(4)?,
            error: r.get(5)?,
            created: r.get(6)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn set_status(
    conn: &Connection,
    account: &str,
    id: i64,
    s: Status,
    error: Option<&str>,
) -> Result<()> {
    conn.execute(
        "UPDATE outbox SET status = ?3, error = ?4, updated = unixepoch() WHERE id = ?1 AND account_id = ?2",
        params![id, account, s.as_str(), error],
    )?;
    Ok(())
}

/// Beanspruchter Eintrag: Rohnachricht, Umschlag-Absender, Empfänger.
type Claimed = (Vec<u8>, String, Vec<String>);

/// Beansprucht einen wartenden Eintrag. Nur `queued` wird gesendet; ein
/// unklarer Versand wird nie automatisch wiederholt.
fn claim(conn: &Connection, account: &str, id: i64) -> Result<Option<Claimed>> {
    let n = conn.execute(
        "UPDATE outbox SET status = 'sending', updated = unixepoch()
         WHERE id = ?1 AND account_id = ?2 AND status = 'queued'",
        params![id, account],
    )?;
    if n == 0 {
        return Ok(None);
    }
    let row = conn
        .query_row(
            "SELECT raw, env_from, env_to FROM outbox WHERE id = ?1 AND account_id = ?2",
            params![id, account],
            |r| {
                Ok((
                    r.get::<_, Vec<u8>>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            },
        )
        .optional()?;
    Ok(row.map(|(raw, from, to)| (raw, from, to.lines().map(str::to_owned).collect())))
}

/// Nach einem Neustart oder einer Sperre: Was mitten im Versand stand, ist
/// unklar. Gibt die Anzahl der betroffenen Einträge zurück.
pub fn recover_interrupted(conn: &Connection) -> Result<usize> {
    Ok(conn.execute(
        "UPDATE outbox SET status = 'unclear',
                error = 'Versand wurde unterbrochen. Bitte im Ordner „Gesendet“ oder beim Empfänger prüfen.',
                updated = unixepoch()
         WHERE status = 'sending'",
        [],
    )?)
}

/// Erneut senden nach ausdrücklicher Bestätigung (unklar oder abgelehnt).
pub fn requeue(conn: &Connection, account: &str, id: i64) -> Result<()> {
    let n = conn.execute(
        "UPDATE outbox SET status = 'queued', error = NULL, updated = unixepoch()
         WHERE id = ?1 AND account_id = ?2 AND status IN ('unclear', 'rejected')",
        params![id, account],
    )?;
    if n == 0 {
        return Err(Error::NotFound);
    }
    Ok(())
}

/// Verwerfen. Ein Eintrag im Versand kann nicht verworfen werden.
pub fn discard(conn: &Connection, account: &str, id: i64) -> Result<()> {
    let n = conn.execute(
        "DELETE FROM outbox WHERE id = ?1 AND account_id = ?2 AND status <> 'sending'",
        params![id, account],
    )?;
    if n == 0 {
        return Err(Error::NotFound);
    }
    Ok(())
}

/// Wartende Einträge eines Kontos.
pub fn queued(conn: &Connection, account: &str) -> Result<Vec<i64>> {
    let mut st = conn
        .prepare("SELECT id FROM outbox WHERE account_id = ?1 AND status = 'queued' ORDER BY id")?;
    let rows = st.query_map([account], |r| r.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Angenommene Einträge ohne Kopie in „Gesendet“.
pub fn missing_copies(conn: &Connection, account: &str) -> Result<Vec<(i64, Vec<u8>)>> {
    let mut st = conn.prepare(
        "SELECT id, raw FROM outbox WHERE account_id = ?1 AND status = 'accepted' AND sent_copy = 0 ORDER BY id",
    )?;
    let rows = st.query_map([account], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn mark_copied(conn: &Connection, account: &str, id: i64) -> Result<()> {
    conn.execute(
        "UPDATE outbox SET sent_copy = 1, updated = unixepoch() WHERE id = ?1 AND account_id = ?2",
        params![id, account],
    )?;
    Ok(())
}

fn sent_folder(conn: &Connection, account: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT name FROM folders WHERE account_id = ?1 AND special_use = 'sent' AND selectable = 1 LIMIT 1",
            [account],
            |r| r.get(0),
        )
        .optional()?)
}

// --------------------------------------------------------------- Versand

/// Sendet einen wartenden Eintrag. Gibt den neuen Status zurück.
pub async fn deliver<D: Db>(
    db: &D,
    account: &Account,
    smtp_password: &str,
    trust: &Trust,
    id: i64,
) -> Result<Status> {
    let Some((raw, from, to)) = db.run(|c| claim(c, &account.id, id))? else {
        return Err(Error::NotFound);
    };
    let transport = crate::smtp::transport(&account.smtp, &account.username, smtp_password, trust)?;

    // Vor der Übertragung: Fehler hier bedeuten sicher „nicht gesendet“.
    if let Err(e) = transport.test_connection().await {
        let err = crate::smtp::classify(&e).to_string();
        db.run(|c| set_status(c, &account.id, id, Status::Queued, Some(&err)))?;
        return Ok(Status::Queued);
    }

    let parse = |s: &str| s.parse::<Address>().map_err(|_| Error::Protocol);
    let envelope = Envelope::new(
        Some(parse(&from)?),
        to.iter().map(|t| parse(t)).collect::<Result<_>>()?,
    )
    .map_err(|_| Error::Protocol)?;

    let (status, err) = match transport.send_raw(&envelope, &raw).await {
        Ok(_) => (Status::Accepted, None),
        Err(e) if e.is_permanent() || e.is_transient() => (
            Status::Rejected,
            Some(format!("Der Server hat die Nachricht abgelehnt ({}).", e.status().map(|c| c.to_string()).unwrap_or_default())),
        ),
        Err(_) => (
            Status::Unclear,
            Some("Versandstatus unklar: Die Verbindung brach während der Übertragung ab. Bitte prüfen, bevor erneut gesendet wird.".to_owned()),
        ),
    };
    db.run(|c| set_status(c, &account.id, id, status, err.as_deref()))?;
    Ok(status)
}

/// Legt fehlende Kopien in „Gesendet“ ab. Gibt die Anzahl abgelegter Kopien
/// zurück. Ohne Ordner „Gesendet“ bleibt die Kopie im Postausgang.
pub async fn store_sent_copies<D: Db>(
    db: &D,
    session: &mut ImapSession,
    account: &str,
) -> Result<usize> {
    let Some(folder) = db.run(|c| sent_folder(c, account))? else {
        return Ok(0);
    };
    let pending = db.run(|c| missing_copies(c, account))?;
    let mut n = 0;
    for (id, raw) in pending {
        session
            .append(&folder, Some("(\\Seen)"), None, &raw)
            .await
            .map_err(imap_err)?;
        db.run(|c| mark_copied(c, account, id))?;
        n += 1;
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::{Security, Server};

    fn konto() -> Account {
        let s = |h: &str| Server {
            host: h.into(),
            port: 465,
            security: Security::Tls,
        };
        Account {
            id: "a".into(),
            name: "Alice Beispiel".into(),
            email: "alice@example.org".into(),
            username: "alice".into(),
            imap: s("imap.example.org"),
            smtp: s("smtp.example.org"),
        }
    }

    fn entwurf() -> Draft {
        Draft {
            to: vec!["Bob <bob@example.org>".into()],
            cc: vec!["carol@example.org".into()],
            bcc: vec!["geheim@example.org".into()],
            subject: "Hallo".into(),
            body: "Text".into(),
            ..Default::default()
        }
    }

    #[test]
    fn bcc_nur_im_umschlag() {
        let o = build(&konto(), entwurf()).unwrap();
        let raw = String::from_utf8(o.raw).unwrap();
        assert!(
            !raw.contains("geheim@example.org"),
            "Bcc darf nicht in der Nachricht stehen"
        );
        assert!(!raw.to_ascii_lowercase().contains("\nbcc:"));
        assert!(o.env_to.contains(&"geheim@example.org".to_string()));
        assert_eq!(o.env_to.len(), 3);
        assert_eq!(o.env_from, "alice@example.org");
    }

    #[test]
    fn kopfzeilen_injektion_abgelehnt() {
        let mut d = entwurf();
        d.subject = "Hallo\r\nBcc: boese@example.org".into();
        assert!(build(&konto(), d).is_err());
        let mut d = entwurf();
        d.to = vec!["bob@example.org\r\nBcc: boese@example.org".into()];
        assert!(build(&konto(), d).is_err());
        let mut d = entwurf();
        d.in_reply_to = Some("<a@b>\r\nBcc: x@example.org".into());
        assert!(build(&konto(), d).is_err());
    }

    #[test]
    fn grenzen() {
        let mut d = entwurf();
        d.to.clear();
        d.cc.clear();
        d.bcc.clear();
        assert!(build(&konto(), d).is_err(), "ohne Empfänger");
        let mut d = entwurf();
        d.to = (0..=MAX_RECIPIENTS)
            .map(|i| format!("p{i}@example.org"))
            .collect();
        assert!(build(&konto(), d).is_err(), "zu viele Empfänger");
        let mut d = entwurf();
        d.body = "x".repeat(MAX_BODY + 1);
        assert!(build(&konto(), d).is_err(), "zu langer Text");
        let mut d = entwurf();
        d.to = vec!["keine-adresse".into()];
        assert!(build(&konto(), d).is_err());
    }

    #[test]
    fn antwortbezug() {
        let mut d = entwurf();
        d.in_reply_to = Some("<1@example.org>".into());
        d.references = vec!["<0@example.org>".into(), "<1@example.org>".into()];
        let raw = String::from_utf8(build(&konto(), d).unwrap().raw).unwrap();
        assert!(raw.contains("In-Reply-To: <1@example.org>"));
        assert!(raw.contains("<0@example.org> <1@example.org>"));
    }
}
