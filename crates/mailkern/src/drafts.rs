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
    /// Angehängte Dateien (im Tresor).
    pub attachments: Vec<AttachmentRef>,
    /// Arbeitskopie eines Entwurfs vom Server (#193).
    pub server: bool,
    /// Server-Arbeitskopie, die seit dem Öffnen nicht gespeichert wurde.
    pub pristine: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftSummary {
    pub id: i64,
    pub to: String,
    pub subject: String,
    pub protected: bool,
    pub updated: i64,
    /// Geänderte Arbeitskopie eines Entwurfs vom Server (#193).
    pub server: bool,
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
    // #193: Arbeitskopie eines Server-Entwurfs: Änderungen vermerken.
    let before = get(conn, account, id)?.data;
    let content = (
        &before.to,
        &before.cc,
        &before.bcc,
        &before.subject,
        &before.body,
    ) != (&d.to, &d.cc, &d.bcc, &d.subject, &d.body)
        || before.html != html;
    if content || (before.encrypt, before.sign) != (d.encrypt, d.sign) {
        crate::server_drafts::touch(conn, id, content)?;
    }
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
                attachments: Vec::new(),
                server: false,
                pristine: false,
            })
        },
    )
    .optional()?
    .ok_or(Error::NotFound)
    .and_then(|mut d| {
        d.attachments = draft_attachments(conn, account, id)?;
        let link = crate::server_drafts::link(conn, account, id)?;
        d.server = link.is_some();
        d.pristine = link.is_some_and(|l| l.rev == 0);
        Ok(d)
    })
}

pub fn list(conn: &Connection, account: &str) -> Result<Vec<DraftSummary>> {
    let mut st = conn.prepare(
        // Unveränderte Arbeitskopien (#193) stehen nur auf dem Server.
        "SELECT d.id, d.to_addrs, d.subject, d.protected, d.updated, o.draft_id IS NOT NULL
         FROM drafts d LEFT JOIN draft_origins o ON o.draft_id = d.id
         WHERE d.account_id = ?1 AND (o.draft_id IS NULL OR o.changed = 1)
         ORDER BY d.updated DESC, d.id DESC",
    )?;
    let rows = st.query_map([account], |r| {
        Ok(DraftSummary {
            id: r.get(0)?,
            to: r.get(1)?,
            subject: r.get(2)?,
            protected: r.get(3)?,
            updated: r.get(4)?,
            server: r.get(5)?,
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

// ---------------------------------------------------------------------------
// Anhänge beim Schreiben
//
// Die Datei wählt der Nutzer im Systemdialog, den der Kern öffnet; der Kern
// liest sie und legt sie sofort im Tresor ab (verschlüsselte Datenbank, nie
// als Klartextdatei). Die Oberfläche kennt nur Nummer, Name und Größe.
// Beim Senden lädt der Kern die Anhänge selbst; danach werden sie gelöscht.
// Nicht gebundene Anhänge (Schreibfenster ohne Entwurf verworfen) räumt
// `purge_orphans` beim Entsperren auf.

/// Ein abgelegter Anhang (für die Oberfläche).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentRef {
    pub id: i64,
    pub name: String,
    pub mime: String,
    pub size: usize,
}

/// Höchstzahl Anhänge je Nachricht.
pub const MAX_COMPOSE_ATTACHMENTS: usize = 50;

/// Typ aus der Dateiendung (nur für die Kennzeichnung im Anhang).
pub fn mime_for(name: &str) -> &'static str {
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "pdf" => "application/pdf",
        "txt" | "log" | "md" => "text/plain",
        "csv" => "text/csv",
        "ics" => "text/calendar",
        "vcf" => "text/vcard",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "zip" => "application/zip",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "odt" => "application/vnd.oasis.opendocument.text",
        "ods" => "application/vnd.oasis.opendocument.spreadsheet",
        "asc" => "application/pgp-keys",
        _ => "application/octet-stream",
    }
}

/// Legt einen Anhang ab. `name` ist der Dateiname (bereinigt, steuert nie
/// einen Pfad).
pub fn add_attachment(
    conn: &Connection,
    account: &str,
    name: &str,
    data: &[u8],
) -> Result<AttachmentRef> {
    if data.len() > crate::send::MAX_ATTACHMENTS {
        return Err(Error::InvalidInput("Anhang ist zu groß (höchstens 20 MB)"));
    }
    if data.is_empty() {
        return Err(Error::InvalidInput("Leere Datei wird nicht angehängt"));
    }
    let name = crate::mime::clean_filename(name);
    let name = if name.is_empty() {
        "Anhang".to_owned()
    } else {
        name
    };
    let mime = mime_for(&name);
    conn.execute(
        "INSERT INTO compose_attachments (account_id, name, mime, data) VALUES (?1, ?2, ?3, ?4)",
        params![account, name, mime, data],
    )?;
    Ok(AttachmentRef {
        id: conn.last_insert_rowid(),
        name,
        mime: mime.to_owned(),
        size: data.len(),
    })
}

fn refs(conn: &Connection, sql: &str, p: &[&dyn rusqlite::ToSql]) -> Result<Vec<AttachmentRef>> {
    let mut st = conn.prepare(sql)?;
    let rows = st.query_map(p, |r| {
        Ok(AttachmentRef {
            id: r.get(0)?,
            name: r.get(1)?,
            mime: r.get(2)?,
            size: r.get::<_, i64>(3)? as usize,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Anhänge eines Entwurfs.
pub fn draft_attachments(
    conn: &Connection,
    account: &str,
    draft: i64,
) -> Result<Vec<AttachmentRef>> {
    refs(
        conn,
        "SELECT id, name, mime, length(data) FROM compose_attachments
         WHERE account_id = ?1 AND draft_id = ?2 ORDER BY id",
        &[&account, &draft],
    )
}

/// Bindet die Anhänge `ids` an den Entwurf; andere bisher gebundene werden
/// gelöscht (im Schreibfenster entfernt).
pub fn bind_attachments(conn: &Connection, account: &str, draft: i64, ids: &[i64]) -> Result<()> {
    let keep: Vec<i64> = ids.to_vec();
    let old = draft_attachments(conn, account, draft)?;
    let mut before: Vec<i64> = old.iter().map(|a| a.id).collect();
    let mut after = keep.clone();
    before.sort_unstable();
    after.sort_unstable();
    if before != after {
        crate::server_drafts::touch(conn, draft, true)?;
    }
    for a in old.iter().filter(|a| !keep.contains(&a.id)) {
        conn.execute("DELETE FROM compose_attachments WHERE id = ?1", [a.id])?;
    }
    for id in keep {
        conn.execute(
            "UPDATE compose_attachments SET draft_id = ?3
             WHERE id = ?1 AND account_id = ?2 AND (draft_id IS NULL OR draft_id = ?3)",
            params![id, account, draft],
        )?;
    }
    Ok(())
}

/// Lädt die Anhänge `ids` des Kontos zum Senden. Fremde oder unbekannte
/// Nummern: Fehler (nichts wird gesendet).
pub fn load_attachments(
    conn: &Connection,
    account: &str,
    ids: &[i64],
) -> Result<Vec<crate::mime::Attachment>> {
    if ids.len() > MAX_COMPOSE_ATTACHMENTS {
        return Err(Error::InvalidInput("Zu viele Anhänge"));
    }
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        let a = conn
            .query_row(
                "SELECT name, mime, data FROM compose_attachments WHERE id = ?1 AND account_id = ?2",
                params![id, account],
                |r| {
                    Ok(crate::mime::Attachment {
                        name: r.get(0)?,
                        mime: r.get(1)?,
                        data: zeroize::Zeroizing::new(r.get(2)?),
                    })
                },
            )
            .optional()?
            .ok_or(Error::NotFound)?;
        out.push(a);
    }
    Ok(out)
}

/// Löscht Anhänge (nach dem Ablegen im Postausgang oder beim Entfernen).
pub fn remove_attachments(conn: &Connection, account: &str, ids: &[i64]) -> Result<()> {
    for id in ids {
        conn.execute(
            "DELETE FROM compose_attachments WHERE id = ?1 AND account_id = ?2",
            params![id, account],
        )?;
    }
    Ok(())
}

/// Löscht nicht gebundene Anhänge, die älter als `max_age` Sekunden sind.
pub fn purge_orphans(conn: &Connection, now: i64, max_age: i64) -> Result<usize> {
    Ok(conn.execute(
        "DELETE FROM compose_attachments WHERE draft_id IS NULL AND created < ?1",
        [now - max_age],
    )?)
}
