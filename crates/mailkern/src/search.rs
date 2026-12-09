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
//! - Filter (Etappe 18): `from:`, `to:`, `subject:`, `has:attachment`,
//!   `is:unread`, `is:flagged`, `before:JJJJ-MM-TT`, `after:JJJJ-MM-TT`
//!   (auch deutsch: `von:`, `an:`, `betreff:`, `hat:anhang`,
//!   `ist:ungelesen`, `ist:markiert`, `vor:`, `nach:`). Werte dürfen in
//!   Anführungszeichen stehen. Spaltennamen setzt der Kern, nie die Eingabe.
//! - Server-Suche (IMAP `UID SEARCH`) nutzt dieselbe Auswertung; die
//!   Kriterien entstehen aus bereinigten Werten (siehe [`imap_criteria`]).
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

/// Ausgewertete Sucheingabe.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Query {
    /// Freie Wörter (Betreff, Absender, Empfänger, Text).
    pub words: Vec<String>,
    pub from: Vec<String>,
    pub to: Vec<String>,
    pub subject: Vec<String>,
    pub has_attachment: bool,
    pub unread: bool,
    pub flagged: bool,
    /// Am oder nach diesem Tag.
    pub after: Option<jiff::civil::Date>,
    /// Vor diesem Tag.
    pub before: Option<jiff::civil::Date>,
    /// Labelnamen (`label:Name`, höchstens [`MAX_LABEL_TERMS`]).
    pub labels: Vec<String>,
    /// Schlüsselwörter zu `labels` (nach [`resolve_labels`]).
    pub keywords: Vec<String>,
}

/// Höchstzahl Label-Bedingungen je Suche.
pub const MAX_LABEL_TERMS: usize = 3;

/// Ordnet Labelnamen ihre Schlüsselwörter zu (bekannte Labels, sonst
/// abgeleitet). Unbekannt und nicht ableitbar: Fehler.
pub fn resolve_labels(conn: &Connection, q: &mut Query) -> Result<()> {
    q.keywords.clear();
    for name in &q.labels {
        let k = crate::labels::resolve(conn, name)?
            .ok_or(Error::InvalidInput("Unbekanntes Label in der Suche"))?;
        q.keywords.push(k);
    }
    Ok(())
}

impl Query {
    pub fn is_empty(&self) -> bool {
        *self == Query::default()
    }

    fn fts(&self) -> Option<String> {
        let mut parts = Vec::new();
        let last = self.words.len().saturating_sub(1);
        for (i, w) in self.words.iter().enumerate() {
            parts.push(if i == last {
                format!("\"{w}\"*")
            } else {
                format!("\"{w}\"")
            });
        }
        for (col, vals) in [
            ("sender", &self.from),
            ("recipients", &self.to),
            ("subject", &self.subject),
        ] {
            for v in vals {
                // Spaltenname fest im Kern; Wert ohne Anführungszeichen.
                parts.push(format!("{col} : \"{v}\"*"));
            }
        }
        (!parts.is_empty()).then(|| parts.join(" "))
    }
}

/// Bereinigt einen Wert: nur Buchstaben, Ziffern, `@ . - _ +` und einzelne
/// Leerzeichen; höchstens [`MAX_TERM_CHARS`] Zeichen.
fn clean_value(v: &str) -> String {
    v.chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| c.is_alphanumeric() || matches!(c, '@' | '.' | '-' | '_' | '+' | ' '))
        .take(MAX_TERM_CHARS)
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Zerlegt die Eingabe in Teile; `"…"` hält Leerzeichen zusammen.
fn tokens(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    for c in input.chars() {
        match c {
            '"' => quoted = !quoted,
            c if c.is_whitespace() && !quoted => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn date(v: &str) -> Result<jiff::civil::Date> {
    v.parse::<jiff::civil::Date>()
        .map_err(|_| Error::InvalidInput("Datum bitte als JJJJ-MM-TT angeben"))
}

/// Wertet die Sucheingabe aus. Unbekannte `schlüssel:wert` gelten als Wort.
pub fn parse(input: &str) -> Result<Query> {
    if input.chars().count() > 500 {
        return Err(Error::InvalidInput("Suchbegriff ist zu lang"));
    }
    let mut q = Query::default();
    let mut terms = 0usize;
    for t in tokens(input) {
        let (key, value) = match t.split_once(':') {
            Some((k, v)) => (k.to_lowercase(), v),
            None => (String::new(), t.as_str()),
        };
        let mut push = |list: &mut Vec<String>, v: &str| {
            let v = clean_value(v);
            if v.chars().any(char::is_alphanumeric) && terms < MAX_TERMS {
                terms += 1;
                list.push(v);
            }
        };
        match key.as_str() {
            "from" | "von" => push(&mut q.from, value),
            "to" | "an" => push(&mut q.to, value),
            "subject" | "betreff" => push(&mut q.subject, value),
            "has" | "hat" if matches!(value.to_lowercase().as_str(), "attachment" | "anhang") => {
                q.has_attachment = true
            }
            "is" | "ist" if matches!(value.to_lowercase().as_str(), "unread" | "ungelesen") => {
                q.unread = true
            }
            "is" | "ist" if matches!(value.to_lowercase().as_str(), "flagged" | "markiert") => {
                q.flagged = true
            }
            "label" | "labels" => {
                let v = value.trim();
                if !v.is_empty() {
                    if q.labels.len() >= MAX_LABEL_TERMS {
                        return Err(Error::InvalidInput("Höchstens 3 Labels je Suche"));
                    }
                    crate::labels::validate_name(v)?;
                    q.labels.push(v.to_owned());
                }
            }
            "after" | "nach" => q.after = Some(date(value)?),
            "before" | "vor" => q.before = Some(date(value)?),
            _ => {
                // Ganzes Token als Wort (Doppelpunkt fällt weg); Leerzeichen
                // in Anführungszeichen trennen Wörter.
                for w in clean_value(&t).split(' ') {
                    push(&mut q.words, w);
                }
            }
        }
    }
    Ok(q)
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

pub(crate) fn imap_date(d: jiff::civil::Date) -> String {
    format!(
        "{}-{}-{}",
        d.day(),
        MONTHS[(d.month() - 1) as usize],
        d.year()
    )
}

/// Kriterien für IMAP `UID SEARCH` (RFC 3501 Abschn. 6.4.4). `None`, wenn
/// nichts zu suchen ist. Werte sind bereinigt (keine Anführungszeichen,
/// Backslashes oder Zeilenumbrüche) und stehen in Anführungszeichen;
/// Nicht-ASCII nur mit `CHARSET UTF-8`. `has:attachment` kann IMAP nicht
/// ausdrücken; das prüft der Kern danach lokal.
pub fn imap_criteria(q: &Query) -> Option<String> {
    let mut c = Vec::new();
    let quoted = |v: &str| format!("\"{v}\"");
    for w in &q.words {
        c.push(format!("TEXT {}", quoted(w)));
    }
    for v in &q.from {
        c.push(format!("FROM {}", quoted(v)));
    }
    for v in &q.to {
        c.push(format!("TO {}", quoted(v)));
    }
    for v in &q.subject {
        c.push(format!("SUBJECT {}", quoted(v)));
    }
    if let Some(d) = q.after {
        c.push(format!("SINCE {}", imap_date(d)));
    }
    if let Some(d) = q.before {
        c.push(format!("BEFORE {}", imap_date(d)));
    }
    if q.unread {
        c.push("UNSEEN".into());
    }
    if q.flagged {
        c.push("FLAGGED".into());
    }
    for k in &q.keywords {
        // Atom (geprüft in labels::valid_keyword), ohne Anführungszeichen.
        if crate::labels::valid_keyword(k) {
            c.push(format!("KEYWORD {k}"));
        }
    }
    if c.is_empty() {
        return None;
    }
    let all = c.join(" ");
    Some(if all.is_ascii() {
        all
    } else {
        format!("CHARSET UTF-8 {all}")
    })
}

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

/// Sucht im Index. Ergebnisse neueste zuerst. Datumsfilter in der
/// Zeitzone des Systems.
pub fn search(conn: &Connection, input: &str, scope: &Scope) -> Result<Vec<Hit>> {
    search_in_zone(conn, input, scope, &crate::dav::ical::system_zone())
}

fn day_start(d: jiff::civil::Date, tz: &jiff::tz::TimeZone) -> Option<i64> {
    tz.to_timestamp(d.to_datetime(jiff::civil::Time::midnight()))
        .ok()
        .map(|t| t.as_second())
}

/// Wie [`search`], mit vorgegebener Zeitzone (Tests).
pub fn search_in_zone(
    conn: &Connection,
    input: &str,
    scope: &Scope,
    tz: &jiff::tz::TimeZone,
) -> Result<Vec<Hit>> {
    if scope.folder.is_some() && scope.account.is_none() {
        return Err(Error::InvalidInput("Ordner ohne Konto"));
    }
    let mut q = parse(input)?;
    if q.is_empty() {
        return Ok(Vec::new());
    }
    resolve_labels(conn, &mut q)?;
    let kw = |i: usize| q.keywords.get(i).map(|k| format!(" {k} "));
    let fts = q.fts();
    let after = q.after.and_then(|d| day_start(d, tz));
    let before = q.before.and_then(|d| day_start(d, tz));
    let filters = "AND (?2 IS NULL OR m.account_id = ?2)
           AND (?3 IS NULL OR m.folder_id = ?3)
           AND (?5 = 0 OR m.has_attachments = 1)
           AND (?6 IS NULL OR m.date >= ?6)
           AND (?7 IS NULL OR m.date < ?7)
           AND (?8 = 0 OR instr(m.flags, '\\Seen') = 0)
           AND (?9 = 0 OR instr(m.flags, '\\Flagged') > 0)
           AND (?10 IS NULL OR instr(' ' || m.flags || ' ', ?10) > 0)
           AND (?11 IS NULL OR instr(' ' || m.flags || ' ', ?11) > 0)
           AND (?12 IS NULL OR instr(' ' || m.flags || ' ', ?12) > 0)";
    let cols = "m.id, m.subject, m.from_addr, m.date, m.flags, m.has_attachments, m.size, m.state,
                coalesce(m.preview, ''), m.encrypted, m.account_id, m.folder_id, f.name";
    let sql = if fts.is_some() {
        format!(
            "SELECT {cols}, snippet(messages_fts, 3, char(2), char(3), '…', 12)
             FROM messages_fts
             JOIN messages m ON m.id = messages_fts.rowid
             JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
             WHERE messages_fts MATCH ?1 {filters}
             ORDER BY m.date DESC, m.id DESC
             LIMIT ?4"
        )
    } else {
        format!(
            "SELECT {cols}, ''
             FROM messages m
             JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
             WHERE ?1 IS NULL {filters}
             ORDER BY m.date DESC, m.id DESC
             LIMIT ?4"
        )
    };
    let mut st = conn.prepare(&sql)?;
    let rows = st.query_map(
        params![
            fts,
            scope.account,
            scope.folder,
            MAX_HITS,
            q.has_attachment,
            after,
            before,
            q.unread,
            q.flagged,
            kw(0),
            kw(1),
            kw(2)
        ],
        hit_row,
    )?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn hit_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Hit> {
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
            forwarded: flags.contains("$Forwarded"),
            has_attachments: r.get(5)?,
            size: r.get(6)?,
            state: r.get(7)?,
            preview: r.get(8)?,
            encrypted,
            labels: crate::labels::user_keywords(&flags),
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
}

/// Treffer zu Server-UIDs eines Ordners (nur lokal vorhandene), neueste
/// zuerst; optional nur mit Anhang.
pub fn hits_for_uids(
    conn: &Connection,
    account: &str,
    folder: i64,
    uids: &[u32],
    has_attachment: bool,
) -> Result<Vec<Hit>> {
    let mut out = Vec::new();
    let mut st = conn.prepare(
        "SELECT m.id, m.subject, m.from_addr, m.date, m.flags, m.has_attachments, m.size, m.state,
                coalesce(m.preview, ''), m.encrypted, m.account_id, m.folder_id, f.name, ''
         FROM messages m
         JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
         WHERE m.account_id = ?1 AND m.folder_id = ?2 AND m.uid = ?3
           AND (?4 = 0 OR m.has_attachments = 1)",
    )?;
    for uid in uids {
        if let Some(h) = st
            .query_map(params![account, folder, uid, has_attachment], hit_row)?
            .next()
        {
            out.push(h?);
        }
    }
    out.sort_by(|a, b| b.row.date.cmp(&a.row.date).then(b.row.id.cmp(&a.row.id)));
    out.truncate(MAX_HITS as usize);
    Ok(out)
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
