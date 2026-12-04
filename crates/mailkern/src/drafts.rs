//! Entwürfe, nur lokal im Tresor (Konzept: „Geschützte Entwürfe im Tresor“).
//!
//! - Inhalte liegen ausschließlich in der SQLCipher-Datenbank, nie als Datei
//!   und nie unverschlüsselt auf dem Server.
//! - Der Antwortbezug (`reply_to`, `protected`, `In-Reply-To`, `References`)
//!   wird beim Anlegen vom Kern aus der Originalnachricht ermittelt und
//!   danach nicht mehr von der Oberfläche geändert. Eine Antwort auf eine
//!   verschlüsselte Nachricht bleibt so auch dann geschützt, wenn die
//!   Originalnachricht inzwischen gelöscht wurde.
//! - Jede Abfrage nennt das Konto (Kontotrennung).

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

use crate::error::{Error, Result};
use crate::send::{MAX_BODY, MAX_SUBJECT_CHARS};

/// Größte Länge eines Empfängerfelds (Rohtext aus der Oberfläche).
pub const MAX_ADDRESS_FIELD: usize = 64 * 1024;
/// Höchstzahl an Entwürfen je Konto.
pub const MAX_DRAFTS: i64 = 1000;

/// Inhalt eines Entwurfs, wie ihn die Oberfläche liefert (fremde Eingabe).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftData {
    pub to: String,
    pub cc: String,
    pub bcc: String,
    pub subject: String,
    pub body: String,
    pub encrypt: bool,
    pub sign: bool,
    /// HTML aus dem Editor (`None`: Nur Text). Wird beim Speichern bereinigt.
    pub html: Option<String>,
}

/// Antwortbezug, vom Kern ermittelt.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplyMeta {
    pub reply_to: Option<i64>,
    /// Antwort auf eine verschlüsselte Nachricht: nur verschlüsselt senden.
    pub protected: bool,
    #[serde(skip)]
    pub in_reply_to: Option<String>,
    #[serde(skip)]
    pub references: Vec<String>,
    /// Weitergeleitete lokale Nachricht (Anhänge holt der Kern beim Senden).
    pub forward_of: Option<i64>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredDraft {
    pub id: i64,
    #[serde(flatten)]
    pub data: DraftData,
    #[serde(flatten)]
    pub meta: ReplyMeta,
    pub updated: i64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftSummary {
    pub id: i64,
    pub to: String,
    pub subject: String,
    pub protected: bool,
    pub updated: i64,
}

fn validate(d: &DraftData) -> Result<()> {
    if [&d.to, &d.cc, &d.bcc]
        .iter()
        .any(|f| f.len() > MAX_ADDRESS_FIELD)
    {
        return Err(Error::InvalidInput("Empfängerfeld ist zu lang"));
    }
    if d.subject.chars().count() > MAX_SUBJECT_CHARS {
        return Err(Error::InvalidInput("Betreff ist zu lang"));
    }
    if d.body.len() > MAX_BODY || d.html.as_ref().is_some_and(|h| h.len() > MAX_BODY) {
        return Err(Error::InvalidInput("Text ist zu lang"));
    }
    Ok(())
}

/// HTML eines Entwurfs bereinigen (wie beim Senden), bevor es in den Tresor geht.
fn clean_html(d: &DraftData) -> Result<Option<String>> {
    d.html.as_deref().map(crate::html::sanitize).transpose()
}

/// Legt einen Entwurf an.
pub fn insert(conn: &Connection, account: &str, d: &DraftData, meta: &ReplyMeta) -> Result<i64> {
    validate(d)?;
    let html = clean_html(d)?;
    let n: i64 = conn.query_row(
        "SELECT count(*) FROM drafts WHERE account_id = ?1",
        [account],
        |r| r.get(0),
    )?;
    if n >= MAX_DRAFTS {
        return Err(Error::InvalidInput("Zu viele Entwürfe"));
    }
    conn.execute(
        "INSERT INTO drafts (account_id, to_addrs, cc_addrs, bcc_addrs, subject, body,
                             encrypt, sign, reply_to, protected, in_reply_to, refs, html, forward_of)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        params![
            account,
            d.to,
            d.cc,
            d.bcc,
            d.subject,
            d.body,
            d.encrypt,
            d.sign,
            meta.reply_to,
            meta.protected,
            meta.in_reply_to,
            meta.references.join(" "),
            html,
            meta.forward_of,
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

/// Ändert den Inhalt. Antwortbezug und Schutzpflicht bleiben unverändert.
pub fn update(conn: &Connection, account: &str, id: i64, d: &DraftData) -> Result<()> {
    validate(d)?;
    let html = clean_html(d)?;
    let n = conn.execute(
        "UPDATE drafts SET to_addrs = ?3, cc_addrs = ?4, bcc_addrs = ?5, subject = ?6,
                body = ?7, encrypt = ?8, sign = ?9, html = ?10, updated = unixepoch()
         WHERE id = ?1 AND account_id = ?2",
        params![
            id, account, d.to, d.cc, d.bcc, d.subject, d.body, d.encrypt, d.sign, html
        ],
    )?;
    if n == 0 {
        return Err(Error::NotFound);
    }
    Ok(())
}

pub fn get(conn: &Connection, account: &str, id: i64) -> Result<StoredDraft> {
    conn.query_row(
        "SELECT to_addrs, cc_addrs, bcc_addrs, subject, body, encrypt, sign,
                reply_to, protected, in_reply_to, refs, updated, html, forward_of
         FROM drafts WHERE id = ?1 AND account_id = ?2",
        params![id, account],
        |r| {
            let refs: String = r.get(10)?;
            Ok(StoredDraft {
                id,
                data: DraftData {
                    to: r.get(0)?,
                    cc: r.get(1)?,
                    bcc: r.get(2)?,
                    subject: r.get(3)?,
                    body: r.get(4)?,
                    encrypt: r.get(5)?,
                    sign: r.get(6)?,
                    html: r.get(12)?,
                },
                meta: ReplyMeta {
                    reply_to: r.get(7)?,
                    protected: r.get(8)?,
                    in_reply_to: r.get(9)?,
                    references: refs.split_whitespace().map(str::to_owned).collect(),
                    forward_of: r.get(13)?,
                },
                updated: r.get(11)?,
            })
        },
    )
    .optional()?
    .ok_or(Error::NotFound)
}

pub fn list(conn: &Connection, account: &str) -> Result<Vec<DraftSummary>> {
    let mut st = conn.prepare(
        "SELECT id, to_addrs, subject, protected, updated FROM drafts
         WHERE account_id = ?1 ORDER BY updated DESC, id DESC",
    )?;
    let rows = st.query_map([account], |r| {
        Ok(DraftSummary {
            id: r.get(0)?,
            to: r.get(1)?,
            subject: r.get(2)?,
            protected: r.get(3)?,
            updated: r.get(4)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn delete(conn: &Connection, account: &str, id: i64) -> Result<()> {
    if conn.execute(
        "DELETE FROM drafts WHERE id = ?1 AND account_id = ?2",
        params![id, account],
    )? == 0
    {
        return Err(Error::NotFound);
    }
    Ok(())
}

/// Antwortbezug aus der Originalnachricht (Rohdaten aus dem Tresor).
pub fn reply_meta(message_id: i64, raw: &[u8]) -> Result<ReplyMeta> {
    let info = crate::mime::reply_info(raw)?;
    Ok(ReplyMeta {
        reply_to: Some(message_id),
        protected: crate::openpgp::pgpmime::is_encrypted(raw),
        in_reply_to: info.message_id,
        references: info.references,
        forward_of: None,
    })
}

/// Bezug einer Weiterleitung: geschützt, wenn das Original verschlüsselt war
/// („Geschütztes Zitat nie unverschlüsselt“, gilt wie bei Antworten).
pub fn forward_meta(message_id: i64, raw: &[u8]) -> ReplyMeta {
    ReplyMeta {
        protected: crate::openpgp::pgpmime::is_encrypted(raw),
        forward_of: Some(message_id),
        ..Default::default()
    }
}
