//! Absender-Aliase je Konto und Absenderwahl beim Senden (#152, Feature
//! 41/42).
//!
//! Ein Alias ist eine weitere Absenderadresse eines Kontos; gesendet wird
//! über den SMTP-Zugang dieses Kontos. Ob der Server die Adresse annimmt
//! (SPF/DKIM, erlaubte Absender), entscheidet der Server; eine Ablehnung
//! erscheint wie jede andere im Postausgang.
//!
//! Vertrauensgrenze: Adressen und Namen kommen aus der Oberfläche oder der
//! Relay-Konfiguration und werden hier geprüft. Beim Senden prüft der Kern,
//! dass die gewählte Adresse zum sendenden Konto gehört; die Oberfläche kann
//! keine beliebige Absenderadresse setzen.

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::account::{self, Account, has_control, validate_email};
use crate::error::{Error, Result};

/// Höchstzahl der Aliase je Konto (wie beim Relay).
pub const MAX_ALIASES: usize = 20;
const MAX_NAME: usize = 100;
/// Zuletzt genutzter Absender (Vorauswahl für neue Nachrichten).
const LAST_KEY: &str = "mail.last_sender";

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Alias {
    pub id: i64,
    pub account_id: String,
    pub email: String,
    pub name: Option<String>,
    /// Vom Relay geliefert: schreibgeschützt.
    pub managed: bool,
}

/// Prüft und normalisiert Adresse und Anzeigename.
pub fn validate(email: &str, name: Option<&str>) -> Result<(String, Option<String>)> {
    let email = email.trim().to_owned();
    validate_email(&email)?;
    let name = name
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(str::to_owned);
    if let Some(n) = &name
        && (n.chars().count() > MAX_NAME || has_control(n) || n.contains(['<', '>', '"']))
    {
        return Err(Error::InvalidInput(
            "Anzeigename ist zu lang oder enthält unzulässige Zeichen",
        ));
    }
    Ok((email, name))
}

fn from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Alias> {
    Ok(Alias {
        id: r.get(0)?,
        account_id: r.get(1)?,
        email: r.get(2)?,
        name: r.get(3)?,
        managed: r.get::<_, i64>(4)? != 0,
    })
}

const COLUMNS: &str = "id, account_id, email, name, managed";

/// Aliase eines Kontos, nach Adresse.
pub fn list(conn: &Connection, account_id: &str) -> Result<Vec<Alias>> {
    let mut st = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM account_aliases WHERE account_id = ?1 ORDER BY email, id"
    ))?;
    let v = st
        .query_map([account_id], from_row)?
        .collect::<rusqlite::Result<_>>()?;
    Ok(v)
}

fn get(conn: &Connection, account_id: &str, id: i64) -> Result<Alias> {
    conn.query_row(
        &format!("SELECT {COLUMNS} FROM account_aliases WHERE account_id = ?1 AND id = ?2"),
        params![account_id, id],
        from_row,
    )
    .optional()?
    .ok_or(Error::InvalidInput("Alias nicht gefunden"))
}

fn check_free(conn: &Connection, acc: &Account, email: &str, except: Option<i64>) -> Result<()> {
    if acc.email.eq_ignore_ascii_case(email) {
        return Err(Error::InvalidInput(
            "Diese Adresse ist schon die Adresse des Kontos",
        ));
    }
    let taken: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM account_aliases
                        WHERE account_id = ?1 AND email = ?2 AND id IS NOT ?3)",
        params![acc.id, email, except],
        |r| r.get(0),
    )?;
    if taken {
        return Err(Error::InvalidInput("Diesen Alias gibt es schon"));
    }
    Ok(())
}

/// Legt einen Alias an (`id = None`) oder ändert ihn. Vom Relay gelieferte
/// Aliase sind schreibgeschützt.
pub fn save(
    conn: &Connection,
    account_id: &str,
    id: Option<i64>,
    email: &str,
    name: Option<&str>,
) -> Result<Alias> {
    let acc = account::get(conn, account_id)?;
    let (email, name) = validate(email, name)?;
    match id {
        Some(id) => {
            if get(conn, account_id, id)?.managed {
                return Err(Error::InvalidInput(
                    "Vom Relay eingerichtet: Dieser Alias kann nicht geändert werden",
                ));
            }
            check_free(conn, &acc, &email, Some(id))?;
            conn.execute(
                "UPDATE account_aliases SET email = ?3, name = ?4
                 WHERE account_id = ?1 AND id = ?2",
                params![account_id, id, email, name],
            )?;
            get(conn, account_id, id)
        }
        None => {
            if list(conn, account_id)?.len() >= MAX_ALIASES {
                return Err(Error::InvalidInput("Höchstens 20 Aliase je Konto"));
            }
            check_free(conn, &acc, &email, None)?;
            conn.execute(
                "INSERT INTO account_aliases (account_id, email, name) VALUES (?1, ?2, ?3)",
                params![account_id, email, name],
            )?;
            get(conn, account_id, conn.last_insert_rowid())
        }
    }
}

/// Löscht einen selbst angelegten Alias.
pub fn delete(conn: &Connection, account_id: &str, id: i64) -> Result<()> {
    if get(conn, account_id, id)?.managed {
        return Err(Error::InvalidInput(
            "Vom Relay eingerichtet: Dieser Alias kann nicht gelöscht werden",
        ));
    }
    conn.execute(
        "DELETE FROM account_aliases WHERE account_id = ?1 AND id = ?2",
        params![account_id, id],
    )?;
    Ok(())
}

/// Ersetzt die vom Relay gelieferten Aliase eines Kontos (alles oder
/// nichts). Ein gleichlautender eigener Alias wird zum verwalteten; die
/// Adresse des Kontos selbst wird übersprungen.
pub fn replace_managed(
    conn: &Connection,
    account_id: &str,
    items: &[(String, Option<String>)],
) -> Result<()> {
    let acc = account::get(conn, account_id)?;
    let mut checked = Vec::with_capacity(items.len());
    for (e, n) in items {
        let (e, n) = validate(e, n.as_deref())?;
        if !acc.email.eq_ignore_ascii_case(&e)
            && !checked
                .iter()
                .any(|(x, _): &(String, Option<String>)| x.eq_ignore_ascii_case(&e))
        {
            checked.push((e, n));
        }
    }
    if checked.len() > MAX_ALIASES {
        return Err(Error::InvalidInput("Höchstens 20 Aliase je Konto"));
    }
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "DELETE FROM account_aliases WHERE account_id = ?1 AND managed = 1",
        [account_id],
    )?;
    for (e, n) in &checked {
        tx.execute(
            "INSERT INTO account_aliases (account_id, email, name, managed)
             VALUES (?1, ?2, ?3, 1)
             ON CONFLICT (account_id, email)
             DO UPDATE SET name = excluded.name, managed = 1",
            params![account_id, e, n],
        )?;
    }
    // Eigene und verwaltete zusammen dürfen die Grenze nicht sprengen.
    let n: i64 = tx.query_row(
        "SELECT count(*) FROM account_aliases WHERE account_id = ?1",
        [account_id],
        |r| r.get(0),
    )?;
    if n as usize > MAX_ALIASES {
        return Err(Error::InvalidInput("Höchstens 20 Aliase je Konto"));
    }
    tx.commit()?;
    Ok(())
}

/// Konto nicht mehr vom Relay verwaltet: seine Aliase werden wieder normal
/// bearbeitbar (nichts wird gelöscht).
pub fn release_managed(conn: &Connection, account_id: &str) -> Result<()> {
    conn.execute(
        "UPDATE account_aliases SET managed = 0 WHERE account_id = ?1",
        [account_id],
    )?;
    Ok(())
}

/// Ein wählbarer Absender.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Sender {
    pub account_id: String,
    pub account_name: String,
    pub email: String,
    /// Anzeigename im Kopf „Von“.
    pub name: String,
    /// `false`: Hauptadresse des Kontos.
    pub alias: bool,
}

/// Alle Absender: je Konto (in Kontoreihenfolge) die Hauptadresse, dann
/// die Aliase.
pub fn senders(conn: &Connection) -> Result<Vec<Sender>> {
    let mut v = Vec::new();
    for a in account::list(conn)? {
        v.push(Sender {
            account_id: a.id.clone(),
            account_name: a.name.clone(),
            email: a.email.clone(),
            name: a.name.clone(),
            alias: false,
        });
        for al in list(conn, &a.id)? {
            v.push(Sender {
                account_id: a.id.clone(),
                account_name: a.name.clone(),
                name: al.name.unwrap_or_else(|| a.name.clone()),
                email: al.email,
                alias: true,
            });
        }
    }
    Ok(v)
}

/// Prüft die gewählte Absenderadresse und gibt das Konto mit Name und
/// Adresse des Absenders zurück (für den Kopf „Von“ und den Umschlag).
/// Nur die Hauptadresse oder ein Alias des Kontos ist erlaubt.
pub fn resolve(conn: &Connection, account_id: &str, email: &str) -> Result<(Account, bool)> {
    let mut acc = account::get(conn, account_id)?;
    if acc.email.eq_ignore_ascii_case(email.trim()) {
        return Ok((acc, false));
    }
    let al: Option<Alias> = conn
        .query_row(
            &format!("SELECT {COLUMNS} FROM account_aliases WHERE account_id = ?1 AND email = ?2"),
            params![account_id, email.trim()],
            from_row,
        )
        .optional()?;
    let al = al.ok_or(Error::InvalidInput(
        "Absenderadresse gehört nicht zu diesem Konto",
    ))?;
    if let Some(n) = al.name {
        acc.name = n;
    }
    acc.email = al.email;
    Ok((acc, true))
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LastSender {
    pub account_id: String,
    pub email: String,
}

pub fn last_sender(conn: &Connection) -> Result<Option<LastSender>> {
    Ok(crate::store::get_setting(conn, LAST_KEY)?.and_then(|v| serde_json::from_str(&v).ok()))
}

pub fn set_last_sender(conn: &Connection, s: &LastSender) -> Result<()> {
    let v =
        serde_json::to_string(s).map_err(|_| Error::InvalidInput("Speichern fehlgeschlagen"))?;
    crate::store::set_setting(conn, LAST_KEY, &v)
}
