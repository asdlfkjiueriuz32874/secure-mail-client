//! Entschlüsselte Kopien verschlüsselter Nachrichten für die lokale Suche.
//!
//! Entscheidung des Inhabers (AGENTS.md Abschn. 8, „Lokale Suche“): nur nach
//! bewusster Wahl in den Einstellungen („Verschlüsselte Nachrichten
//! durchsuchbar machen“, Standard aus). Dann gilt:
//! - Nach erfolgreicher Entschlüsselung (Integrität geprüft, wie beim Lesen)
//!   liegen Betreff und Text als Kopie in `decrypted_copies`, verknüpft mit
//!   der Nachricht, und im Volltextindex. Beides nur in der verschlüsselten
//!   Datenbank (SQLCipher), nie in Dateien oder Logs.
//! - Wird die Nachricht gelöscht, verschwinden Kopie und Indexeintrag mit
//!   ihr (Fremdschlüssel mit `ON DELETE CASCADE`, Trigger im Index).
//! - Beim Abschalten werden alle Kopien gelöscht und die Indexeinträge
//!   verschlüsselter Nachrichten wieder auf Absender und Empfänger reduziert.
//! - Die Kopie ersetzt nie die Transportverschlüsselung; die Rohnachricht
//!   bleibt unverändert verschlüsselt gespeichert.
//! - Klartext liegt nur kurz im Arbeitsspeicher (`Zeroizing`) und wird nie
//!   protokolliert.

use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension, params};
use sequoia_openpgp::Cert;
use zeroize::Zeroizing;

use crate::error::Result;
use crate::mime::MAX_SEARCH_TEXT;
use crate::openpgp::{keystore, pgpmime};

const SETTING: &str = "search_encrypted";

/// Entschlüsselter Betreff und Text (nur im Arbeitsspeicher).
pub type Plain = (Zeroizing<String>, Zeroizing<String>);
/// Schlüssel je Konto: private (eigene) und öffentliche.
pub type KeyCache = HashMap<String, (Vec<Cert>, Vec<Cert>)>;

/// Nachrichten je Durchlauf.
pub const BATCH: u32 = 10;

/// Ob verschlüsselte Nachrichten durchsuchbar gemacht werden.
pub fn enabled(conn: &Connection) -> Result<bool> {
    Ok(conn
        .query_row(
            "SELECT value FROM settings WHERE key = ?1",
            [SETTING],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .is_some_and(|v| v == "1"))
}

/// Schaltet die Funktion ein oder aus. Ausschalten löscht alle Kopien und
/// nimmt Betreff und Text verschlüsselter Nachrichten aus dem Index
/// (in einer Transaktion: ganz oder gar nicht).
pub fn set_enabled(conn: &mut Connection, on: bool) -> Result<()> {
    let tx = conn.transaction()?;
    if on {
        tx.execute(
            "INSERT INTO settings (key, value) VALUES (?1, '1')
             ON CONFLICT (key) DO UPDATE SET value = '1'",
            [SETTING],
        )?;
        // Früher nicht entschlüsselbare erneut versuchen.
        tx.execute(
            "UPDATE messages SET decrypt_state = 0 WHERE encrypted = 1 AND decrypt_state = 2",
            [],
        )?;
    } else {
        tx.execute("DELETE FROM settings WHERE key = ?1", [SETTING])?;
        let ids: Vec<(i64, String, String, String)> = {
            let mut st = tx.prepare(
                "SELECT m.id, m.subject, m.from_addr, m.to_addrs FROM messages m
                 JOIN decrypted_copies d ON d.message_id = m.id",
            )?;
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                .collect::<rusqlite::Result<_>>()?
        };
        for (id, subject, from, to) in ids {
            crate::search::index_message(&tx, id, &subject, &from, &to, "", true)?;
        }
        tx.execute("DELETE FROM decrypted_copies", [])?;
        tx.execute(
            "UPDATE messages SET decrypt_state = 0 WHERE encrypted = 1",
            [],
        )?;
    }
    tx.commit()?;
    Ok(())
}

/// Nach einem Schlüsselimport: nicht entschlüsselbare erneut versuchen.
pub fn retry_failed(conn: &Connection) -> Result<()> {
    conn.execute(
        "UPDATE messages SET decrypt_state = 0 WHERE encrypted = 1 AND decrypt_state = 2",
        [],
    )?;
    Ok(())
}

/// Anzahl verschlüsselter Nachrichten, die noch auf die Kopie warten.
pub fn pending(conn: &Connection) -> Result<i64> {
    if !enabled(conn)? {
        return Ok(0);
    }
    Ok(conn.query_row(
        "SELECT count(*) FROM messages WHERE encrypted = 1 AND decrypt_state = 0 AND raw IS NOT NULL",
        [],
        |r| r.get(0),
    )?)
}

/// Legt die Kopie ab und ersetzt den Indexeintrag (Betreff und Text aus dem
/// entschlüsselten Inhalt). Ist die Funktion inzwischen aus, passiert nichts.
pub fn store_copy(conn: &Connection, id: i64, subject: &str, body: &str) -> Result<bool> {
    if !enabled(conn)? {
        return Ok(false);
    }
    let Some((from, to)): Option<(String, String)> = conn
        .query_row(
            "SELECT from_addr, to_addrs FROM messages WHERE id = ?1 AND encrypted = 1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
    else {
        return Ok(false);
    };
    let mut end = body.len().min(MAX_SEARCH_TEXT);
    while !body.is_char_boundary(end) {
        end -= 1;
    }
    let body = &body[..end];
    conn.execute(
        "INSERT INTO decrypted_copies (message_id, subject, body) VALUES (?1, ?2, ?3)
         ON CONFLICT (message_id) DO UPDATE SET subject = excluded.subject, body = excluded.body",
        params![id, subject, body],
    )?;
    crate::search::index_message(conn, id, subject, &from, &to, body, false)?;
    conn.execute("UPDATE messages SET decrypt_state = 1 WHERE id = ?1", [id])?;
    Ok(true)
}

/// Nicht entschlüsselbar (kein passender Schlüssel, Integrität verletzt).
pub fn mark_failed(conn: &Connection, id: i64) -> Result<()> {
    conn.execute("UPDATE messages SET decrypt_state = 2 WHERE id = ?1", [id])?;
    Ok(())
}

/// Entschlüsselt bis zu `limit` wartende Nachrichten und legt die Kopien
/// ab. Gibt die Anzahl bearbeiteter Nachrichten zurück (0 = fertig oder aus).
///
/// `open` entschlüsselt eine Rohnachricht mit den Schlüsseln des Kontos und
/// liefert Betreff und Text, oder `None`, wenn das nicht gelingt. In der App
/// ist das [`open_with_keys`]; Tests setzen eine Nachbildung der
/// OpenPGP-Schicht ein.
pub fn process<F>(conn: &Connection, limit: u32, mut open: F) -> Result<usize>
where
    F: FnMut(&Connection, &str, &[u8]) -> Result<Option<Plain>>,
{
    if !enabled(conn)? {
        return Ok(0);
    }
    let rows: Vec<(i64, String)> = {
        let mut st = conn.prepare(
            "SELECT id, account_id FROM messages
             WHERE encrypted = 1 AND decrypt_state = 0 AND raw IS NOT NULL
             ORDER BY id LIMIT ?1",
        )?;
        st.query_map([limit], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?
    };
    for (id, account) in &rows {
        // Einzeln laden: nie viele Rohnachrichten zugleich im Speicher.
        let raw: Option<Vec<u8>> = conn
            .query_row("SELECT raw FROM messages WHERE id = ?1", [id], |r| r.get(0))
            .optional()?
            .flatten();
        let Some(raw) = raw.map(Zeroizing::new) else {
            mark_failed(conn, *id)?;
            continue;
        };
        match open(conn, account, &raw)? {
            Some((subject, body)) => {
                store_copy(conn, *id, &subject, &body)?;
            }
            None => mark_failed(conn, *id)?,
        }
    }
    Ok(rows.len())
}

/// Entschlüsselt mit den Schlüsseln aus dem Tresor (wie beim Lesen,
/// Integrität vor Freigabe geprüft). Schlüssel werden je Konto einmal
/// geladen und im `cache` gehalten.
pub fn open_with_keys(
    cache: &mut KeyCache,
) -> impl FnMut(&Connection, &str, &[u8]) -> Result<Option<Plain>> + '_ {
    move |conn, account, raw| {
        if !cache.contains_key(account) {
            let secrets = keystore::secret_keys(conn, account)?;
            let publics = keystore::public_keys(conn)?;
            cache.insert(account.to_owned(), (secrets, publics));
        }
        let (secrets, publics) = &cache[account];
        Ok(match pgpmime::open(raw, secrets, publics) {
            Ok(o) if o.crypto.encrypted && o.crypto.decrypt_error.is_none() => {
                Some((Zeroizing::new(o.view.subject), Zeroizing::new(o.view.text)))
            }
            _ => None,
        })
    }
}
