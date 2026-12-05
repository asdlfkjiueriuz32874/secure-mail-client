//! Ordner anlegen (IMAP `CREATE` + `SUBSCRIBE`).
//!
//! - Der Name ist Nutzereingabe: höchstens 100 Zeichen, keine
//!   Steuerzeichen, kein Hierarchie-Trenner des Servers, keine
//!   Platzhalter (`*`, `%`). Er wird als modifiziertes UTF-7 (RFC 3501
//!   Abschn. 5.1.3) an den Server gegeben.
//! - Unterordner nur unter Ordnern dieses Kontos und nur, wenn der Server
//!   einen Trenner meldet (sonst kennt er keine Hierarchie).
//! - Erst nach Erfolg auf dem Server wird der Ordner lokal eingetragen.

use rusqlite::{Connection, OptionalExtension, params};

use crate::error::{Error, Result};
use crate::imap::ImapSession;
use crate::store::Db;
use crate::sync::imap_err;

fn invalid(m: &'static str) -> Error {
    Error::InvalidInput(m)
}

/// Kodiert einen Ordnernamen als modifiziertes UTF-7 (RFC 3501 5.1.3).
pub fn encode_mutf7(s: &str) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+,";
    let mut out = String::new();
    let mut pending: Vec<u16> = Vec::new();
    let flush = |pending: &mut Vec<u16>, out: &mut String| {
        if pending.is_empty() {
            return;
        }
        let bytes: Vec<u8> = pending.iter().flat_map(|u| u.to_be_bytes()).collect();
        out.push('&');
        let (mut acc, mut bits) = (0u32, 0u32);
        for b in bytes {
            acc = (acc << 8) | b as u32;
            bits += 8;
            while bits >= 6 {
                bits -= 6;
                out.push(T[((acc >> bits) & 63) as usize] as char);
            }
        }
        if bits > 0 {
            out.push(T[((acc << (6 - bits)) & 63) as usize] as char);
        }
        out.push('-');
        pending.clear();
    };
    for c in s.chars() {
        if (' '..='~').contains(&c) {
            flush(&mut pending, &mut out);
            if c == '&' {
                out.push_str("&-");
            } else {
                out.push(c);
            }
        } else {
            let mut buf = [0u16; 2];
            pending.extend_from_slice(c.encode_utf16(&mut buf));
        }
    }
    flush(&mut pending, &mut out);
    out
}

/// Prüft einen Ordnernamen (ohne Pfad) gegen den Trenner des Servers.
pub fn validate_name(name: &str, delimiter: Option<&str>) -> Result<String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 100 {
        return Err(invalid(
            "Ordnername fehlt oder ist zu lang (höchstens 100 Zeichen)",
        ));
    }
    if name.chars().any(|c| c.is_control()) || name.contains(['*', '%']) {
        return Err(invalid("Ordnername enthält unzulässige Zeichen"));
    }
    if delimiter.is_some_and(|d| !d.is_empty() && name.contains(d)) {
        return Err(invalid(
            "Ordnername darf das Trennzeichen des Servers nicht enthalten",
        ));
    }
    if name.eq_ignore_ascii_case("INBOX") {
        return Err(invalid("„INBOX“ ist reserviert"));
    }
    Ok(name.to_owned())
}

/// Vollständiger Servername des neuen Ordners (unter `parent_id` oder auf
/// oberster Ebene) samt Trenner.
pub fn plan_create(
    conn: &Connection,
    account: &str,
    parent_id: Option<i64>,
    name: &str,
) -> Result<(String, Option<String>)> {
    let (prefix, delimiter) = match parent_id {
        Some(pid) => {
            let (pname, delim): (String, Option<String>) = conn
                .query_row(
                    "SELECT name, delimiter FROM folders WHERE id = ?1 AND account_id = ?2",
                    params![pid, account],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?
                .ok_or(Error::NotFound)?;
            let Some(d) = delim.filter(|d| !d.is_empty()) else {
                return Err(invalid("Der Server unterstützt keine Unterordner"));
            };
            (format!("{pname}{d}"), Some(d))
        }
        None => {
            let delim: Option<String> = conn
                .query_row(
                    "SELECT delimiter FROM folders WHERE account_id = ?1 AND delimiter IS NOT NULL
                     ORDER BY id LIMIT 1",
                    [account],
                    |r| r.get(0),
                )
                .optional()?
                .flatten();
            (String::new(), delim)
        }
    };
    let clean = validate_name(name, delimiter.as_deref())?;
    let full = format!("{prefix}{}", encode_mutf7(&clean));
    if full.len() > 1000 {
        return Err(invalid("Ordnerpfad ist zu lang"));
    }
    let exists: Option<i64> = conn
        .query_row(
            "SELECT id FROM folders WHERE account_id = ?1 AND name = ?2",
            params![account, full],
            |r| r.get(0),
        )
        .optional()?;
    if exists.is_some() {
        return Err(invalid("Diesen Ordner gibt es schon"));
    }
    Ok((full, delimiter))
}

/// Legt den Ordner auf dem Server an, abonniert ihn und trägt ihn lokal
/// ein. Gibt die lokale Ordner-ID zurück.
pub async fn create<D: Db>(
    db: &D,
    session: &mut ImapSession,
    account: &str,
    full: &str,
    delimiter: Option<&str>,
) -> Result<i64> {
    session.create(full).await.map_err(|e| match e {
        async_imap::error::Error::No(_) => Error::InvalidInput(
            "Der Server hat das Anlegen abgelehnt (Name vergeben oder nicht erlaubt)",
        ),
        other => imap_err(other),
    })?;
    // Abonnieren ist für die Anzeige in anderen Programmen; scheitert es,
    // bleibt der Ordner trotzdem angelegt.
    let _ = session.subscribe(full).await;
    db.run(|c| {
        c.execute(
            "INSERT INTO folders (account_id, name, delimiter, selectable) VALUES (?1, ?2, ?3, 1)
             ON CONFLICT (account_id, name) DO UPDATE SET selectable = 1",
            params![account, full, delimiter],
        )?;
        Ok(c.query_row(
            "SELECT id FROM folders WHERE account_id = ?1 AND name = ?2",
            params![account, full],
            |r| r.get(0),
        )?)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::decode_mutf7;

    #[test]
    fn utf7_hin_und_zurueck() {
        for s in [
            "INBOX",
            "Entwürfe",
            "Gelöscht",
            "A&B",
            "日本語",
            "Projekte 2026",
            "😀 Spaß",
            "&&",
        ] {
            let e = encode_mutf7(s);
            assert!(e.is_ascii(), "{e}");
            assert_eq!(decode_mutf7(&e), s, "{e}");
        }
        assert_eq!(encode_mutf7("Entwürfe"), "Entw&APw-rfe");
        assert_eq!(encode_mutf7("A&B"), "A&-B");
    }

    #[test]
    fn namen() {
        assert_eq!(validate_name("  Projekte ", Some("/")).unwrap(), "Projekte");
        for bad in [
            "",
            "   ",
            "a/b",
            "a*",
            "a%",
            "x\ny",
            "inbox",
            &"x".repeat(101),
        ] {
            assert!(validate_name(bad, Some("/")).is_err(), "{bad:?}");
        }
        assert!(validate_name("a.b", Some("/")).is_ok());
        assert!(validate_name("a.b", Some(".")).is_err());
    }
}
