//! Labels für Nachrichten (IMAP-Schlüsselwörter, RFC 3501 `KEYWORD`).
//!
//! - Ein Label hat einen Anzeigenamen und ein festes Schlüsselwort, das auf
//!   dem Server an der Nachricht steht (`UID STORE ±FLAGS.SILENT (kw)`).
//!   Umbenennen ändert nur den Namen; das Schlüsselwort bleibt, damit
//!   vorhandene Markierungen gültig bleiben.
//! - Das Schlüsselwort entsteht aus dem Namen: Leerzeichen → `_`, dann
//!   modifiziertes UTF-7 (nur ASCII-Atomzeichen). Namen mit IMAP-Sonder-
//!   zeichen oder führendem `$` (reservierte System-Schlüsselwörter) werden
//!   abgelehnt.
//! - Die Liste liegt verschlüsselt im Tresor (`settings`, Schlüssel
//!   `labels`), höchstens 100 Labels.
//! - Lokal erst nach Erfolg auf dem Server (wie bei Markierungen).

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::imap::ImapSession;
use crate::remove;
use crate::store::Db;
use crate::sync::imap_err;

const SETTING: &str = "labels";
/// Höchstzahl Labels.
pub const MAX_LABELS: usize = 100;
/// Höchstzahl Schlüsselwörter, die je Nachricht gespeichert werden.
pub const MAX_KEYWORDS: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Label {
    pub name: String,
    pub keyword: String,
    /// Farbe nur auf diesem Gerät: Schlüssel der Palette
    /// ([`crate::dav::store::COLOR_KEYS`]), sonst grau.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

fn invalid(m: &'static str) -> Error {
    Error::InvalidInput(m)
}

/// Gültiges IMAP-Schlüsselwort (Atom ohne Sonderzeichen, nicht `\…`).
pub fn valid_keyword(k: &str) -> bool {
    !k.is_empty()
        && k.len() <= 100
        && !k.starts_with('\\')
        && k.bytes().all(|b| {
            (0x21..0x7f).contains(&b)
                && !matches!(b, b'(' | b')' | b'{' | b'%' | b'*' | b'"' | b'\\' | b']')
        })
}

/// Vom Nutzer vergebene Schlüsselwörter einer Nachricht (ohne System-
/// markierungen und reservierte `$…`-Schlüsselwörter).
pub fn user_keywords(flags: &str) -> Vec<String> {
    flags
        .split_whitespace()
        .filter(|f| valid_keyword(f) && !f.starts_with('$'))
        .filter(|f| {
            !matches!(
                f.to_ascii_lowercase().as_str(),
                "junk" | "nonjunk" | "notjunk"
            )
        })
        .map(str::to_owned)
        .collect()
}

/// Prüft einen Labelnamen.
pub fn validate_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 40 {
        return Err(invalid(
            "Labelname fehlt oder ist zu lang (höchstens 40 Zeichen)",
        ));
    }
    if name.starts_with('$')
        || name.chars().any(|c| {
            c.is_control() || matches!(c, '(' | ')' | '{' | '%' | '*' | '"' | '\\' | ']' | '_')
        })
    {
        return Err(invalid("Labelname enthält unzulässige Zeichen"));
    }
    Ok(name.to_owned())
}

/// Schlüsselwort zu einem (geprüften) Namen.
pub fn keyword_for(name: &str) -> String {
    crate::folders::encode_mutf7(&name.replace(' ', "_"))
}

/// Anzeigename zu einem fremden Schlüsselwort (ohne Label-Eintrag).
pub fn display_for(keyword: &str) -> String {
    crate::mime::clean_header(&crate::store::decode_mutf7(keyword).replace('_', " "))
}

pub fn list(conn: &Connection) -> Result<Vec<Label>> {
    let v: Option<String> = conn
        .query_row(
            "SELECT value FROM settings WHERE key = ?1",
            [SETTING],
            |r| r.get(0),
        )
        .optional()?;
    let mut labels: Vec<Label> = v
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    // Nur Palettenwerte gelangen in die Oberfläche.
    for l in &mut labels {
        if l.color
            .as_deref()
            .is_some_and(|c| !crate::dav::store::COLOR_KEYS.contains(&c))
        {
            l.color = None;
        }
    }
    Ok(labels)
}

fn save(conn: &Connection, labels: &[Label]) -> Result<()> {
    let json = serde_json::to_string(labels).map_err(|_| Error::Protocol)?;
    conn.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2)
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        params![SETTING, json],
    )?;
    Ok(())
}

fn name_taken(labels: &[Label], name: &str, except: Option<&str>) -> bool {
    labels
        .iter()
        .any(|l| Some(l.keyword.as_str()) != except && l.name.to_lowercase() == name.to_lowercase())
}

/// Legt ein Label an.
pub fn create(conn: &Connection, name: &str) -> Result<Label> {
    let name = validate_name(name)?;
    let mut labels = list(conn)?;
    if labels.len() >= MAX_LABELS {
        return Err(invalid("Zu viele Labels (höchstens 100)"));
    }
    let keyword = keyword_for(&name);
    if !valid_keyword(&keyword) {
        return Err(invalid("Labelname enthält unzulässige Zeichen"));
    }
    if name_taken(&labels, &name, None)
        || labels
            .iter()
            .any(|l| l.keyword.eq_ignore_ascii_case(&keyword))
    {
        return Err(invalid("Dieses Label gibt es schon"));
    }
    let label = Label {
        name,
        keyword,
        color: None,
    };
    labels.push(label.clone());
    save(conn, &labels)?;
    Ok(label)
}

/// Benennt ein Label um (Schlüsselwort bleibt).
pub fn rename(conn: &Connection, keyword: &str, name: &str) -> Result<Label> {
    let name = validate_name(name)?;
    let mut labels = list(conn)?;
    if name_taken(&labels, &name, Some(keyword)) {
        return Err(invalid("Dieses Label gibt es schon"));
    }
    let l = labels
        .iter_mut()
        .find(|l| l.keyword == keyword)
        .ok_or(Error::NotFound)?;
    l.name = name;
    let out = l.clone();
    save(conn, &labels)?;
    Ok(out)
}

/// Setzt die Farbe eines Labels (`None`: keine). Nur Palettenschlüssel;
/// nur lokal, das Schlüsselwort auf dem Server bleibt unverändert.
pub fn set_color(conn: &Connection, keyword: &str, color: Option<&str>) -> Result<Label> {
    if let Some(c) = color
        && !crate::dav::store::COLOR_KEYS.contains(&c)
    {
        return Err(invalid("Farbe ist nicht in der Palette"));
    }
    let mut labels = list(conn)?;
    let l = labels
        .iter_mut()
        .find(|l| l.keyword == keyword)
        .ok_or(Error::NotFound)?;
    l.color = color.map(str::to_owned);
    let out = l.clone();
    save(conn, &labels)?;
    Ok(out)
}

/// Entfernt ein Label aus der Liste. Markierungen auf dem Server bleiben;
/// sie erscheinen dann unter ihrem Schlüsselwort.
pub fn delete(conn: &Connection, keyword: &str) -> Result<()> {
    let mut labels = list(conn)?;
    let before = labels.len();
    labels.retain(|l| l.keyword != keyword);
    if labels.len() == before {
        return Err(Error::NotFound);
    }
    save(conn, &labels)
}

/// Schlüsselwort zu einem Namen aus der Suche: bekanntes Label, sonst
/// abgeleitet (für Labels anderer Geräte).
pub fn resolve(conn: &Connection, name: &str) -> Result<Option<String>> {
    let labels = list(conn)?;
    if let Some(l) = labels
        .iter()
        .find(|l| l.name.to_lowercase() == name.to_lowercase())
    {
        return Ok(Some(l.keyword.clone()));
    }
    let k = keyword_for(name.trim());
    Ok(valid_keyword(&k).then_some(k))
}

/// Setzt oder entfernt ein Label an Nachrichten: erst auf dem Server, dann
/// lokal. Lehnt der Server eigene Schlüsselwörter ab, bleibt alles wie es war.
pub async fn set<D: Db>(
    db: &D,
    session: &mut ImapSession,
    account: &str,
    folder_id: i64,
    message_ids: &[i64],
    keyword: &str,
    on: bool,
) -> Result<usize> {
    if !valid_keyword(keyword) || keyword.starts_with('$') {
        return Err(invalid("Ungültiges Label"));
    }
    let plan = db.run(|c| remove::plan(c, account, folder_id, message_ids, true))?;
    let mbox = session.select(&plan.folder).await.map_err(imap_err)?;
    if mbox.uid_validity != Some(plan.uidvalidity) {
        return Err(Error::UidValidityChanged);
    }
    let set = plan
        .uids
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(",");
    // Setzen und mit eigenem FETCH prüfen (manche Server lehnen eigene
    // Schlüsselwörter ab oder speichern sie nicht dauerhaft).
    let confirmed = crate::actions::store_verified(
        session,
        &set,
        &plan.uids,
        keyword,
        on,
        |fl| matches!(fl, async_imap::types::Flag::Custom(k) if k.eq_ignore_ascii_case(keyword)),
    )
    .await?;
    if !confirmed {
        return Err(invalid(
            "Der Server hat das Label nicht übernommen (eigene Labels werden dort nicht unterstützt)",
        ));
    }
    db.run(|c| {
        set_local(
            c,
            account,
            folder_id,
            plan.uidvalidity,
            &plan.uids,
            keyword,
            on,
        )
    })
}

/// Label lokal setzen oder entfernen.
pub fn set_local(
    conn: &mut Connection,
    account: &str,
    folder_id: i64,
    uidvalidity: u32,
    uids: &[u32],
    keyword: &str,
    on: bool,
) -> Result<usize> {
    let tx = conn.transaction()?;
    let current: Option<Option<u32>> = tx
        .query_row(
            "SELECT uidvalidity FROM folders WHERE id = ?1 AND account_id = ?2",
            params![folder_id, account],
            |r| r.get(0),
        )
        .optional()?;
    if current.flatten() != Some(uidvalidity) {
        return Err(Error::UidValidityChanged);
    }
    let mut n = 0;
    for uid in uids {
        let flags: Option<String> = tx
            .query_row(
                "SELECT flags FROM messages WHERE account_id = ?1 AND folder_id = ?2 AND uid = ?3",
                params![account, folder_id, uid],
                |r| r.get(0),
            )
            .optional()?;
        let Some(flags) = flags else { continue };
        let mut list: Vec<&str> = flags
            .split_whitespace()
            .filter(|f| !f.eq_ignore_ascii_case(keyword))
            .collect();
        if on {
            list.push(keyword);
        }
        list.sort_unstable();
        tx.execute(
            "UPDATE messages SET flags = ?4 WHERE account_id = ?1 AND folder_id = ?2 AND uid = ?3",
            params![account, folder_id, uid, list.join(" ")],
        )?;
        n += 1;
    }
    tx.commit()?;
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn namen_und_schluesselwoerter() {
        assert_eq!(keyword_for("Wichtig"), "Wichtig");
        assert_eq!(keyword_for("Kunde Müller"), "Kunde_M&APw-ller");
        assert_eq!(display_for("Kunde_M&APw-ller"), "Kunde Müller");
        for n in ["Wichtig", "Kunde Müller", "Rechnung 2026", "日本"] {
            let n = validate_name(n).unwrap();
            assert!(valid_keyword(&keyword_for(&n)), "{n}");
        }
        for bad in [
            "",
            "$Junk",
            "a(b",
            "x*",
            "a\"b",
            "a\\b",
            "a]b",
            "a_b",
            "x\ny",
            &"x".repeat(41),
        ] {
            assert!(validate_name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn benutzer_schluesselwoerter() {
        let f = "$Forwarded Junk NonJunk Wichtig \\Seen Kunde_M&APw-ller";
        assert_eq!(user_keywords(f), vec!["Wichtig", "Kunde_M&APw-ller"]);
        assert!(!valid_keyword("a(b"));
        assert!(!valid_keyword("\\Seen"));
        assert!(valid_keyword("$label1"));
    }
}
