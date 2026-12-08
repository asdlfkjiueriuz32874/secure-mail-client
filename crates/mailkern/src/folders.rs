//! Ordner anlegen (IMAP `CREATE` + `SUBSCRIBE`), umbenennen (`RENAME`) und
//! löschen (`DELETE`).
//!
//! - Der Name ist Nutzereingabe: höchstens 100 Zeichen, keine
//!   Steuerzeichen, kein Hierarchie-Trenner des Servers, keine
//!   Platzhalter (`*`, `%`). Er wird als modifiziertes UTF-7 (RFC 3501
//!   Abschn. 5.1.3) an den Server gegeben.
//! - Unterordner nur unter Ordnern dieses Kontos und nur, wenn der Server
//!   einen Trenner meldet (sonst kennt er keine Hierarchie).
//! - Erst nach Erfolg auf dem Server wird der Ordner lokal eingetragen.
//! - Spezialordner (Posteingang, Gesendet, Entwürfe, Papierkorb, Spam,
//!   Archiv) lassen sich weder umbenennen noch löschen.
//! - Umbenennen nimmt Unterordner mit (RFC 3501 6.3.5); Nachrichten bleiben
//!   an ihrer lokalen Ordner-ID. Löschen nur ohne Unterordner und nur, wenn
//!   die bestätigte Nachrichtenzahl der des Servers entspricht.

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

/// Ordner dieses Kontos: Name, Trenner, Spezialrolle.
fn own_folder(
    conn: &Connection,
    account: &str,
    id: i64,
) -> Result<(String, Option<String>, Option<String>, bool)> {
    conn.query_row(
        "SELECT name, delimiter, special_use, selectable FROM folders WHERE id = ?1 AND account_id = ?2",
        params![id, account],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )
    .optional()?
    .ok_or(Error::NotFound)
}

fn is_protected(name: &str, special: Option<&str>) -> bool {
    special.is_some() || name.eq_ignore_ascii_case("INBOX")
}

/// Namen der Unterordner (alle Ebenen) von `name` mit Trenner `delim`.
fn descendants(
    conn: &Connection,
    account: &str,
    name: &str,
    delim: &str,
) -> Result<Vec<(i64, String)>> {
    let prefix = format!("{name}{delim}");
    let mut st = conn.prepare("SELECT id, name FROM folders WHERE account_id = ?1")?;
    let rows = st
        .query_map([account], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows
        .into_iter()
        .filter(|(_, n)| n.starts_with(&prefix))
        .collect())
}

/// Geplantes Umbenennen (Servernamen alt und neu).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenamePlan {
    pub folder_id: i64,
    pub old: String,
    pub new: String,
    pub delimiter: Option<String>,
}

/// Prüft das Umbenennen: eigener Ordner, kein Spezialordner, gültiger und
/// freier Name auf derselben Ebene.
pub fn plan_rename(
    conn: &Connection,
    account: &str,
    folder_id: i64,
    name: &str,
) -> Result<RenamePlan> {
    let (old, delim, special, _) = own_folder(conn, account, folder_id)?;
    if is_protected(&old, special.as_deref()) {
        return Err(invalid("Spezialordner lassen sich nicht umbenennen"));
    }
    let delim = delim.filter(|d| !d.is_empty());
    let clean = validate_name(name, delim.as_deref())?;
    let prefix = delim
        .as_deref()
        .and_then(|d| old.rfind(d).map(|i| old[..i + d.len()].to_owned()))
        .unwrap_or_default();
    let new = format!("{prefix}{}", encode_mutf7(&clean));
    if new == old {
        return Err(invalid("Der Name ist unverändert"));
    }
    if new.len() > 1000 {
        return Err(invalid("Ordnerpfad ist zu lang"));
    }
    let exists: Option<i64> = conn
        .query_row(
            "SELECT id FROM folders WHERE account_id = ?1 AND name = ?2",
            params![account, new],
            |r| r.get(0),
        )
        .optional()?;
    if exists.is_some() {
        return Err(invalid("Diesen Ordner gibt es schon"));
    }
    Ok(RenamePlan {
        folder_id,
        old,
        new,
        delimiter: delim,
    })
}

/// Lokaler Teil des Umbenennens: Ordner und alle Unterordner.
pub fn rename_local(conn: &mut Connection, account: &str, plan: &RenamePlan) -> Result<()> {
    let tx = conn.transaction()?;
    let children = match plan.delimiter.as_deref() {
        Some(d) => descendants(&tx, account, &plan.old, d)?,
        None => Vec::new(),
    };
    let n = tx.execute(
        "UPDATE folders SET name = ?3 WHERE id = ?1 AND account_id = ?2 AND name = ?4",
        params![plan.folder_id, account, plan.new, plan.old],
    )?;
    if n == 0 {
        return Err(Error::NotFound);
    }
    for (id, name) in children {
        let renamed = format!("{}{}", plan.new, &name[plan.old.len()..]);
        tx.execute(
            "UPDATE folders SET name = ?3 WHERE id = ?1 AND account_id = ?2",
            params![id, account, renamed],
        )?;
    }
    tx.commit()?;
    Ok(())
}

/// Benennt den Ordner auf dem Server um (Abo mit) und danach lokal.
pub async fn rename<D: Db>(
    db: &D,
    session: &mut ImapSession,
    account: &str,
    plan: &RenamePlan,
) -> Result<()> {
    session
        .rename(&plan.old, &plan.new)
        .await
        .map_err(|e| match e {
            async_imap::error::Error::No(_) => Error::InvalidInput(
                "Der Server hat das Umbenennen abgelehnt (Name vergeben oder nicht erlaubt)",
            ),
            other => imap_err(other),
        })?;
    // Abo nur für andere Programme; Fehler ändern nichts am Ergebnis.
    let _ = session.unsubscribe(&plan.old).await;
    let _ = session.subscribe(&plan.new).await;
    db.run(|c| rename_local(c, account, plan))
}

/// Geplantes Löschen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeletePlan {
    pub folder_id: i64,
    pub name: String,
    pub selectable: bool,
}

/// Prüft das Löschen: eigener Ordner, kein Spezialordner, ohne Unterordner.
pub fn plan_delete(conn: &Connection, account: &str, folder_id: i64) -> Result<DeletePlan> {
    let (name, delim, special, selectable) = own_folder(conn, account, folder_id)?;
    if is_protected(&name, special.as_deref()) {
        return Err(invalid("Spezialordner lassen sich nicht löschen"));
    }
    if let Some(d) = delim.as_deref().filter(|d| !d.is_empty())
        && !descendants(conn, account, &name, d)?.is_empty()
    {
        return Err(invalid(
            "Der Ordner hat Unterordner. Bitte zuerst die Unterordner löschen oder verschieben.",
        ));
    }
    Ok(DeletePlan {
        folder_id,
        name,
        selectable,
    })
}

/// Zahl der Nachrichten im Ordner laut Server (für die Sicherheitsabfrage).
pub async fn server_count(session: &mut ImapSession, plan: &DeletePlan) -> Result<u32> {
    if !plan.selectable {
        return Ok(0);
    }
    let mb = session
        .status(&plan.name, "(MESSAGES)")
        .await
        .map_err(imap_err)?;
    Ok(mb.exists)
}

/// Löscht den Ordner auf dem Server und lokal (samt Nachrichten). Nur, wenn
/// der Server noch genau `confirmed` Nachrichten meldet.
pub async fn delete<D: Db>(
    db: &D,
    session: &mut ImapSession,
    account: &str,
    plan: &DeletePlan,
    confirmed: u32,
) -> Result<()> {
    if server_count(session, plan).await? != confirmed {
        return Err(invalid(
            "Die Zahl der Nachrichten im Ordner hat sich geändert. Bitte erneut bestätigen.",
        ));
    }
    session.delete(&plan.name).await.map_err(|e| match e {
        async_imap::error::Error::No(_) => {
            Error::InvalidInput("Der Server hat das Löschen abgelehnt")
        }
        other => imap_err(other),
    })?;
    let _ = session.unsubscribe(&plan.name).await;
    db.run(|c| {
        c.execute(
            "DELETE FROM folders WHERE id = ?1 AND account_id = ?2",
            params![plan.folder_id, account],
        )?;
        Ok(())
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
