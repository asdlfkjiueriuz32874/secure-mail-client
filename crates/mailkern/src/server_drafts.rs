//! Entwürfe aus dem IMAP-Entwurfsordner bearbeiten (#193).
//!
//! Bearbeitet wird eine Arbeitskopie im Tresor (ein lokaler Entwurf mit
//! Verweis auf die Server-Nachricht). Erst beim Speichern geht die neue
//! Fassung per `APPEND` in denselben Ordner; die alte UID wird nur nach
//! bestätigtem `APPEND` entfernt.
//!
//! Vertrauensgrenze: Die Server-Nachricht ist fremde Eingabe (Grenzen für
//! Empfänger, Betreff, Text und Anhänge; HTML wird bereinigt). War sie
//! verschlüsselt oder antwortet sie auf eine verschlüsselte Nachricht, gilt
//! die Schutzpflicht: Sie verlässt den Kern nur verschlüsselt.
//!
//! Wiederholung ohne Duplikat: Jede Fassung (`rev`) erhält genau eine
//! `Message-ID`, die vor dem Hochladen im Tresor steht. Liegt sie schon im
//! Ordner, wird nicht erneut hochgeladen; ältere Versuche werden mit der
//! alten Nachricht entfernt.

use rusqlite::{Connection, OptionalExtension, params};

use crate::drafts::{self, DraftData, ReplyMeta};
use crate::error::{Error, Result};
use crate::imap::ImapSession;
use crate::mime::{self, Attachment};
use crate::store::Db;
use crate::sync::imap_err;

/// Herkunft einer Arbeitskopie auf dem Server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Origin {
    pub folder_id: i64,
    pub uidvalidity: u32,
    pub uid: u32,
}

/// Aus der Server-Nachricht gelesener Entwurf.
#[derive(Debug)]
pub struct Imported {
    pub data: DraftData,
    pub meta: ReplyMeta,
    pub attachments: Vec<Attachment>,
}

/// Herkunft und Rohdaten einer Nachricht des Entwurfsordners dieses Kontos.
pub fn source(conn: &Connection, account: &str, message: i64) -> Result<(Origin, Vec<u8>)> {
    let (folder_id, uidvalidity, uid, raw, special): (
        i64,
        Option<u32>,
        u32,
        Option<Vec<u8>>,
        Option<String>,
    ) = conn
        .query_row(
            "SELECT m.folder_id, f.uidvalidity, m.uid, m.raw, f.special_use
             FROM messages m JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
             WHERE m.id = ?1 AND m.account_id = ?2",
            params![message, account],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?
        .ok_or(Error::NotFound)?;
    if special.as_deref() != Some("drafts") {
        return Err(Error::InvalidInput(
            "Nur Nachrichten aus dem Entwurfsordner lassen sich bearbeiten",
        ));
    }
    let origin = Origin {
        folder_id,
        uidvalidity: uidvalidity.ok_or(Error::NotFound)?,
        uid,
    };
    Ok((origin, raw.ok_or(Error::MessageTooLarge)?))
}

fn address_list(a: Option<&mail_parser::Address<'_>>) -> Result<String> {
    let mut out = Vec::new();
    for x in a.iter().flat_map(|a| a.iter()) {
        let Some(address) = x.address.as_deref().map(mime::clean_header) else {
            continue;
        };
        let name = x
            .name
            .as_deref()
            .map(mime::clean_header)
            .filter(|n| !n.is_empty());
        out.push(match address.parse::<lettre::Address>() {
            Ok(email) => lettre::message::Mailbox::new(name, email).to_string(),
            // Unvollständige Adresse eines Entwurfs: unverändert anzeigen.
            Err(_) => address,
        });
        if out.len() > crate::send::MAX_RECIPIENTS {
            return Err(Error::InvalidInput("Zu viele Empfänger"));
        }
    }
    Ok(out.join(", "))
}

/// Liest einen Entwurf aus Klartext-MIME (bei PGP/MIME: dem entschlüsselten
/// Inhalt). Was nicht vollständig übernommen werden kann, wird abgelehnt,
/// damit beim Speichern nichts verloren geht.
pub fn parse_draft(content: &[u8]) -> Result<Imported> {
    let m = mime::parse(content)?;
    let subject = mime::clean_header(m.subject().unwrap_or(""));
    if subject.chars().count() > crate::send::MAX_SUBJECT_CHARS {
        return Err(Error::InvalidInput("Betreff ist zu lang"));
    }
    let html = match mime::html_source(content)? {
        Some(h) => Some(crate::html::sanitize(&h.html)?),
        None => None,
    };
    let body = match &html {
        Some(h) => crate::html::to_text(h),
        None => m
            .body_text(0)
            .map(|b| b.replace("\r\n", "\n"))
            .unwrap_or_default(),
    };
    if body.len() > crate::send::MAX_BODY {
        return Err(Error::InvalidInput("Text ist zu lang"));
    }
    let count = m.attachment_count();
    if count > drafts::MAX_COMPOSE_ATTACHMENTS {
        return Err(Error::InvalidInput("Zu viele Anhänge"));
    }
    let mut attachments = Vec::with_capacity(count);
    let mut total = 0;
    for i in 0..count {
        let a = mime::attachment(content, i)?;
        total += a.data.len();
        if total > crate::send::MAX_ATTACHMENTS {
            return Err(Error::InvalidInput(
                "Anhänge sind zu groß (höchstens 20 MB)",
            ));
        }
        if !a.data.is_empty() {
            attachments.push(a);
        }
    }
    let in_reply_to = m.in_reply_to().as_text().and_then(mime::msg_id);
    let mut references: Vec<String> = m
        .references()
        .as_text_list()
        .map(|l| l.iter().filter_map(|r| mime::msg_id(r)).collect())
        .or_else(|| {
            m.references()
                .as_text()
                .and_then(mime::msg_id)
                .map(|r| vec![r])
        })
        .unwrap_or_default();
    references.truncate(50);
    Ok(Imported {
        data: DraftData {
            to: address_list(m.to())?,
            cc: address_list(m.cc())?,
            bcc: address_list(m.bcc())?,
            subject,
            body,
            encrypt: false,
            sign: false,
            html,
        },
        meta: ReplyMeta {
            in_reply_to,
            references,
            ..Default::default()
        },
        attachments,
    })
}

/// PGP/MIME anderer Programme führt Empfänger, Betreff und Bezug teils nur
/// außen. Fehlen sie innen, gelten die äußeren Kopfzeilen.
pub fn fill_from_outer(imported: &mut Imported, raw: &[u8]) -> Result<()> {
    let m = mime::parse(raw)?;
    let d = &mut imported.data;
    if d.to.is_empty() && d.cc.is_empty() && d.bcc.is_empty() {
        d.to = address_list(m.to())?;
        d.cc = address_list(m.cc())?;
        d.bcc = address_list(m.bcc())?;
    }
    if d.subject.is_empty() {
        let s = mime::clean_header(m.subject().unwrap_or(""));
        if s != crate::openpgp::outgoing::OBSCURED_SUBJECT {
            d.subject = s;
        }
    }
    if imported.meta.in_reply_to.is_none() {
        imported.meta.in_reply_to = m.in_reply_to().as_text().and_then(mime::msg_id);
    }
    Ok(())
}

/// Nach dem Versand einer Arbeitskopie: die Server-Fassung im Hintergrund in
/// den Papierkorb (wie beim Löschen, #147). Gibt die abzugleichenden Ordner
/// zurück; ist sie nicht mehr da, passiert nichts.
pub fn discard_original(conn: &mut Connection, account: &str, o: &Origin) -> Result<Vec<i64>> {
    let id: Option<i64> = conn
        .query_row(
            "SELECT m.id FROM messages m JOIN folders f ON f.id = m.folder_id
             WHERE m.account_id = ?1 AND m.folder_id = ?2 AND m.uid = ?3 AND f.uidvalidity = ?4",
            params![account, o.folder_id, o.uid, o.uidvalidity],
            |r| r.get(0),
        )
        .optional()?;
    let Some(id) = id else {
        return Ok(Vec::new());
    };
    // Ohne Papierkorb wird endgültig gelöscht: Die Nachricht ist versendet.
    let plan = crate::remove::plan(conn, account, o.folder_id, &[id], true)?;
    crate::remove::enqueue(conn, account, &plan)?;
    Ok(vec![o.folder_id])
}

/// Vorhandene Arbeitskopie zu genau dieser Server-Nachricht.
pub fn find_copy(conn: &Connection, account: &str, o: &Origin) -> Result<Option<i64>> {
    Ok(conn
        .query_row(
            "SELECT draft_id FROM draft_origins
             WHERE account_id = ?1 AND folder_id = ?2 AND uidvalidity = ?3 AND uid = ?4",
            params![account, o.folder_id, o.uidvalidity, o.uid],
            |r| r.get(0),
        )
        .optional()?)
}

/// Räumt nie geänderte Arbeitskopien des Kontos weg (außer `keep`). Sie
/// enthalten nichts, was nicht auf dem Server liegt.
pub fn purge_unchanged(conn: &Connection, account: &str, keep: Option<i64>) -> Result<usize> {
    Ok(conn.execute(
        "DELETE FROM drafts WHERE account_id = ?1 AND id IS NOT ?2 AND id IN
             (SELECT draft_id FROM draft_origins WHERE account_id = ?1 AND changed = 0)",
        params![account, keep],
    )?)
}

/// Antwortet der Entwurf auf eine lokal bekannte verschlüsselte Nachricht?
fn quotes_protected(conn: &Connection, account: &str, meta: &ReplyMeta) -> Result<bool> {
    let Some(id) = &meta.in_reply_to else {
        return Ok(false);
    };
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM messages
                        WHERE account_id = ?1 AND encrypted = 1 AND message_id IN (?2, ?3))",
        params![account, id, id.trim_matches(['<', '>'])],
        |r| r.get(0),
    )?)
}

/// Legt die Arbeitskopie an (alles oder nichts). `encrypted`: Die
/// Server-Nachricht war verschlüsselt.
pub fn import(
    conn: &Connection,
    account: &str,
    origin: &Origin,
    mut imported: Imported,
    encrypted: bool,
) -> Result<i64> {
    let tx = conn.unchecked_transaction()?;
    imported.meta.protected = encrypted || quotes_protected(&tx, account, &imported.meta)?;
    imported.data.encrypt = imported.meta.protected;
    let id = drafts::insert(&tx, account, &imported.data, &imported.meta)?;
    let mut ids = Vec::new();
    for a in &imported.attachments {
        ids.push(drafts::add_attachment(&tx, account, &a.name, &a.data)?.id);
    }
    drafts::bind_attachments(&tx, account, id, &ids)?;
    tx.execute(
        "INSERT INTO draft_origins (draft_id, account_id, folder_id, uidvalidity, uid)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            id,
            account,
            origin.folder_id,
            origin.uidvalidity,
            origin.uid
        ],
    )?;
    tx.commit()?;
    Ok(id)
}

/// Vermerkt eine Änderung der Arbeitskopie. `content`: Inhalt (nicht nur
/// die Schutzwahl) geändert; dann erscheint sie unter „Entwürfe (lokal)“.
pub(crate) fn touch(conn: &Connection, draft: i64, content: bool) -> Result<()> {
    conn.execute(
        "UPDATE draft_origins SET rev = rev + 1, changed = max(changed, ?2) WHERE draft_id = ?1",
        params![draft, content],
    )?;
    Ok(())
}

/// Stand der Arbeitskopie zum Server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub origin: Origin,
    /// Zahl der Änderungen seit dem Öffnen.
    pub rev: i64,
    uploads: Vec<(i64, String)>,
}

pub fn link(conn: &Connection, account: &str, draft: i64) -> Result<Option<Link>> {
    Ok(conn
        .query_row(
            "SELECT folder_id, uidvalidity, uid, rev, uploads FROM draft_origins
             WHERE draft_id = ?1 AND account_id = ?2",
            params![draft, account],
            |r| {
                let uploads: String = r.get(4)?;
                Ok(Link {
                    origin: Origin {
                        folder_id: r.get(0)?,
                        uidvalidity: r.get(1)?,
                        uid: r.get(2)?,
                    },
                    rev: r.get(3)?,
                    uploads: uploads
                        .lines()
                        .filter_map(|l| l.split_once(' '))
                        .filter_map(|(rev, id)| Some((rev.parse().ok()?, id.to_owned())))
                        .collect(),
                })
            },
        )
        .optional()?)
}

impl Link {
    /// Wurde schon einmal versucht hochzuladen?
    pub fn tried(&self) -> bool {
        !self.uploads.is_empty()
    }
}

/// Auftrag zum Ersetzen der Server-Fassung.
#[derive(Clone, Debug)]
pub struct Replace {
    pub folder_id: i64,
    pub folder: String,
    pub uidvalidity: u32,
    pub uid: u32,
    /// `Message-ID` der neuen Fassung.
    pub message_id: String,
    /// Frühere Versuche, die ebenfalls entfernt werden.
    pub older: Vec<String>,
    /// Papierkorb (Ausweg ohne UIDPLUS).
    pub trash: Option<String>,
}

/// Legt die `Message-ID` dieser Fassung fest und speichert sie, bevor etwas
/// zum Server geht. `fresh` wird nur verwendet, wenn es noch keine gibt.
pub fn prepare(conn: &Connection, account: &str, draft: i64, fresh: &str) -> Result<Replace> {
    let l = link(conn, account, draft)?.ok_or(Error::NotFound)?;
    let (folder, uidvalidity): (String, Option<u32>) = conn
        .query_row(
            "SELECT name, uidvalidity FROM folders
             WHERE id = ?1 AND account_id = ?2 AND selectable = 1",
            params![l.origin.folder_id, account],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .ok_or(Error::NotFound)?;
    if uidvalidity != Some(l.origin.uidvalidity) {
        return Err(Error::UidValidityChanged);
    }
    let known = l.uploads.iter().find(|(rev, _)| *rev == l.rev);
    let message_id = known.map_or_else(|| fresh.to_owned(), |(_, id)| id.clone());
    if known.is_none() {
        conn.execute(
            "UPDATE draft_origins SET uploads = uploads || ?2 WHERE draft_id = ?1",
            params![draft, format!("{} {message_id}\n", l.rev)],
        )?;
    }
    let trash = conn
        .query_row(
            "SELECT name FROM folders WHERE account_id = ?1 AND special_use = 'trash'
             AND selectable = 1 ORDER BY id LIMIT 1",
            [account],
            |r| r.get(0),
        )
        .optional()?;
    Ok(Replace {
        folder_id: l.origin.folder_id,
        folder,
        uidvalidity: l.origin.uidvalidity,
        uid: l.origin.uid,
        older: l
            .uploads
            .iter()
            .filter(|(_, id)| *id != message_id)
            .map(|(_, id)| id.clone())
            .collect(),
        message_id,
        trash,
    })
}

async fn find(session: &mut ImapSession, message_id: &str) -> Result<Vec<u32>> {
    if !message_id.is_ascii()
        || message_id
            .chars()
            .any(|c| c.is_control() || "\"\\".contains(c))
    {
        return Err(Error::Protocol);
    }
    Ok(session
        .uid_search(format!("HEADER Message-ID \"{message_id}\""))
        .await
        .map_err(imap_err)?
        .into_iter()
        .collect())
}

/// Lädt die neue Fassung hoch und entfernt danach die alte. Scheitert das
/// Hochladen, bleibt alles unverändert.
pub async fn replace<D: Db>(
    db: &D,
    session: &mut ImapSession,
    account: &str,
    r: &Replace,
    raw: &[u8],
) -> Result<()> {
    // Gesperrt oder alte Sitzung: nichts auf dem Server verändern.
    db.run(|c| crate::store::local_uids(c, account, r.folder_id).map(|_| ()))?;
    let caps = session.capabilities().await.map_err(imap_err)?;
    let uidplus = caps.has_str("UIDPLUS");
    let move_to = r.trash.as_deref().filter(|_| caps.has_str("MOVE"));
    // Ohne Weg, die alte Fassung zu entfernen, entstünde ein Duplikat.
    if !uidplus && move_to.is_none() {
        return Err(Error::DeleteUnsupported);
    }
    let mbox = session.select(&r.folder).await.map_err(imap_err)?;
    if mbox.uid_validity != Some(r.uidvalidity) {
        return Err(Error::UidValidityChanged);
    }
    if find(session, &r.message_id).await?.is_empty() {
        session
            .append(&r.folder, Some("(\\Draft \\Seen)"), None, raw)
            .await
            .map_err(imap_err)?;
    }
    let mut old = vec![r.uid];
    for id in &r.older {
        old.extend(find(session, id).await?);
    }
    old.sort_unstable();
    old.dedup();
    db.run(|c| crate::store::local_uids(c, account, r.folder_id).map(|_| ()))?;
    let set = old.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
    match move_to {
        _ if uidplus => crate::remove::mark_and_expunge(session, &set).await?,
        Some(trash) => {
            session.uid_mv(&set, trash).await.map_err(imap_err)?;
        }
        None => return Err(Error::DeleteUnsupported),
    }
    db.run(|c| crate::store::delete_uids(c, account, r.folder_id, r.uidvalidity, &old))?;
    Ok(())
}
