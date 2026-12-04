//! Lokale Volltextsuche (SQLite FTS5) im Tresor.
//!
//! - Der Index liegt in der SQLCipher-Datenbank, nie außerhalb.
//! - Verschlüsselte Nachrichten: Betreff und Text werden standardmäßig nicht
//!   indiziert, nur Absender und Empfänger, die ohnehin unverschlüsselt im
//!   Kopf stehen. Nur wenn der Nutzer „Verschlüsselte Nachrichten
//!   durchsuchbar machen“ einschaltet, kommen sie aus der entschlüsselten
//!   Kopie in den Index (siehe `decrypted`). Fundstellen verschlüsselter
//!   Nachrichten werden nie als Ausschnitt gezeigt.
//! - Suchbegriffe sind fremde Eingabe für die FTS5-Abfragesprache: Jedes
//!   Wort wird als Zeichenkette in Anführungszeichen übergeben; Operatoren,
//!   Spaltenfilter und Klammern aus der Eingabe wirken nicht.
//! - Suchbegriffe werden weder gespeichert noch protokolliert.

use rusqlite::{Connection, params};
use serde::Serialize;

use crate::error::{Error, Result};
use crate::store::MessageRow;

/// Höchstzahl an Treffern.
pub const MAX_HITS: u32 = 200;
/// Höchstzahl an Wörtern und Länge eines Wortes in der Abfrage.
const MAX_TERMS: usize = 10;
const MAX_TERM_CHARS: usize = 64;
/// Nachrichten je Durchlauf beim Nachindizieren.
pub const INDEX_BATCH: u32 = 200;

/// Markierung für Fundstellen im Ausschnitt (Steuerzeichen, kommen im
/// bereinigten Text nicht vor).
pub const MARK_START: char = '\u{2}';
pub const MARK_END: char = '\u{3}';

/// Wandelt eine Eingabe in eine sichere FTS5-Abfrage: alle Wörter müssen
/// vorkommen, das letzte auch als Wortanfang. `None` bei leerer Eingabe.
pub fn fts_query(input: &str) -> Option<String> {
    let terms: Vec<String> = input
        .split_whitespace()
        .map(|t| {
            t.chars()
                .filter(|c| c.is_alphanumeric() || matches!(c, '@' | '.' | '-' | '_' | '+'))
                .take(MAX_TERM_CHARS)
                .collect::<String>()
        })
        .filter(|t| t.chars().any(char::is_alphanumeric))
        .take(MAX_TERMS)
        .collect();
    if terms.is_empty() {
        return None;
    }
    let last = terms.len() - 1;
    Some(
        terms
            .iter()
            .enumerate()
            .map(|(i, t)| {
                // Anführungszeichen gibt es nach dem Filtern nicht mehr.
                if i == last {
                    format!("\"{t}\"*")
                } else {
                    format!("\"{t}\"")
                }
            })
            .collect::<Vec<_>>()
            .join(" "),
    )
}

/// Trägt eine Nachricht in den Index ein (oder ersetzt sie).
pub fn index_message(
    conn: &Connection,
    id: i64,
    subject: &str,
    sender: &str,
    recipients: &str,
    body: &str,
    encrypted: bool,
) -> Result<()> {
    conn.execute("DELETE FROM messages_fts WHERE rowid = ?1", [id])?;
    let (subject, body) = if encrypted { ("", "") } else { (subject, body) };
    conn.execute(
        "INSERT INTO messages_fts (rowid, subject, sender, recipients, body) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![id, subject, sender, recipients, body],
    )?;
    conn.execute("UPDATE messages SET indexed = 1 WHERE id = ?1", [id])?;
    Ok(())
}

/// Indiziert bis zu `limit` noch nicht erfasste Nachrichten. Gibt die Anzahl
/// zurück (0 = fertig).
pub fn index_pending(conn: &Connection, limit: u32) -> Result<usize> {
    let ids: Vec<i64> = {
        let mut st = conn.prepare("SELECT id FROM messages WHERE indexed = 0 LIMIT ?1")?;
        st.query_map([limit], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?
    };
    // Einzeln laden, damit nie viele Rohnachrichten zugleich im Speicher liegen.
    for &id in &ids {
        let (subject, from, to, raw): (String, String, String, Option<Vec<u8>>) = conn.query_row(
            "SELECT subject, from_addr, to_addrs, raw FROM messages WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        let raw = raw.map(zeroize::Zeroizing::new);
        let (text, encrypted) = match raw.as_deref().map(|r| crate::mime::summarize(r)) {
            Some(Ok(s)) => (s.search_text, s.encrypted),
            _ => (String::new(), false),
        };
        index_message(conn, id, &subject, &from, &to, &text, encrypted)?;
    }
    Ok(ids.len())
}

/// Noch nicht indizierte Nachrichten.
pub fn pending(conn: &Connection) -> Result<i64> {
    Ok(
        conn.query_row("SELECT count(*) FROM messages WHERE indexed = 0", [], |r| {
            r.get(0)
        })?,
    )
}

/// Bereich der Suche.
#[derive(Clone, Debug, Default)]
pub struct Scope {
    /// Nur dieses Konto; `None` = alle Konten.
    pub account: Option<String>,
    /// Nur dieser Ordner (setzt ein Konto voraus).
    pub folder: Option<i64>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Hit {
    #[serde(flatten)]
    pub row: MessageRow,
    pub account_id: String,
    pub folder_id: i64,
    pub folder: String,
    /// Ausschnitt mit Fundstellen zwischen [`MARK_START`] und [`MARK_END`];
    /// leer, wenn der Text nicht passt oder nicht indiziert ist.
    pub snippet: String,
}

/// Sucht im Index. Ergebnisse neueste zuerst.
pub fn search(conn: &Connection, input: &str, scope: &Scope) -> Result<Vec<Hit>> {
    if input.chars().count() > 500 {
        return Err(Error::InvalidInput("Suchbegriff ist zu lang"));
    }
    if scope.folder.is_some() && scope.account.is_none() {
        return Err(Error::InvalidInput("Ordner ohne Konto"));
    }
    let Some(q) = fts_query(input) else {
        return Ok(Vec::new());
    };
    let mut st = conn.prepare(
        "SELECT m.id, m.subject, m.from_addr, m.date, m.flags, m.has_attachments, m.size, m.state,
                coalesce(m.preview, ''), m.encrypted, m.account_id, m.folder_id, f.name,
                snippet(messages_fts, 3, char(2), char(3), '…', 12)
         FROM messages_fts
         JOIN messages m ON m.id = messages_fts.rowid
         JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
         WHERE messages_fts MATCH ?1
           AND (?2 IS NULL OR m.account_id = ?2)
           AND (?3 IS NULL OR m.folder_id = ?3)
         ORDER BY m.date DESC, m.id DESC
         LIMIT ?4",
    )?;
    let rows = st.query_map(params![q, scope.account, scope.folder, MAX_HITS], |r| {
        let flags: String = r.get(4)?;
        let encrypted: bool = r.get(9)?;
        let name: String = r.get(12)?;
        let snippet: String = r.get(13)?;
        Ok(Hit {
            row: MessageRow {
                id: r.get(0)?,
                subject: r.get(1)?,
                from: r.get(2)?,
                date: r.get(3)?,
                seen: flags.contains("\\Seen"),
                flagged: flags.contains("\\Flagged"),
                answered: flags.contains("\\Answered"),
                has_attachments: r.get(5)?,
                size: r.get(6)?,
                state: r.get(7)?,
                preview: r.get(8)?,
                encrypted,
            },
            account_id: r.get(10)?,
            folder_id: r.get(11)?,
            folder: crate::mime::clean_header(&crate::store::decode_mutf7(&name)),
            snippet: if encrypted || !snippet.contains(MARK_START) {
                String::new()
            } else {
                snippet
            },
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abfrage_wird_entschaerft() {
        assert_eq!(fts_query("  ").as_deref(), None);
        assert_eq!(fts_query("angebot").as_deref(), Some("\"angebot\"*"));
        assert_eq!(
            fts_query("Angebot März").as_deref(),
            Some("\"Angebot\" \"März\"*")
        );
        // Operatoren, Spaltenfilter, Klammern und Anführungszeichen wirken nicht.
        assert_eq!(
            fts_query("body:geheim OR (x) \"y\" NEAR/2 -z *").as_deref(),
            Some("\"bodygeheim\" \"OR\" \"x\" \"y\" \"NEAR2\" \"-z\"*")
        );
        assert_eq!(
            fts_query("bob@example.org").as_deref(),
            Some("\"bob@example.org\"*")
        );
        let viele = "a ".repeat(50);
        assert_eq!(
            fts_query(&viele).unwrap().matches('"').count(),
            2 * MAX_TERMS
        );
    }
}
