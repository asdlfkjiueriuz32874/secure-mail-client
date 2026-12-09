//! Konten: Modell, Prüfung der Eingaben und Ablage in der Tresor-Datenbank.

use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::error::{Error, Result};

/// Verbindungsart. Unverschlüsselte Verbindungen gibt es nicht.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Security {
    /// TLS ab dem ersten Byte (IMAPS 993, SMTPS 465). Bevorzugt.
    Tls,
    /// STARTTLS (IMAP 143, Submission 587). TLS vor der Anmeldung ist Pflicht.
    StartTls,
}

impl Security {
    pub fn as_str(self) -> &'static str {
        match self {
            Security::Tls => "tls",
            Security::StartTls => "starttls",
        }
    }

    pub fn parse(s: &str) -> Result<Security> {
        match s {
            "tls" => Ok(Security::Tls),
            "starttls" => Ok(Security::StartTls),
            _ => Err(Error::InvalidInput(
                "Verbindungsart muss TLS oder STARTTLS sein",
            )),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Server {
    pub host: String,
    pub port: u16,
    pub security: Security,
}

/// Eingaben beim Anlegen eines Kontos.
#[derive(Clone, Debug)]
pub struct NewAccount {
    pub name: String,
    pub email: String,
    pub username: String,
    pub imap: Server,
    pub smtp: Server,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub id: String,
    pub name: String,
    pub email: String,
    pub username: String,
    pub imap: Server,
    pub smtp: Server,
}

const MAX_NAME: usize = 100;
const MAX_FIELD: usize = 254;

impl NewAccount {
    /// Prüft und normalisiert alle Felder (Vertrauensgrenze: Nutzereingabe).
    pub fn validate(mut self) -> Result<NewAccount> {
        self.name = self.name.trim().to_owned();
        self.email = self.email.trim().to_owned();
        self.username = self.username.trim().to_owned();
        if self.name.is_empty() || self.name.chars().count() > MAX_NAME || has_control(&self.name) {
            return Err(Error::InvalidInput("Kontoname fehlt oder ist zu lang"));
        }
        validate_email(&self.email)?;
        if self.username.is_empty()
            || self.username.len() > MAX_FIELD
            || has_control(&self.username)
        {
            return Err(Error::InvalidInput(
                "Benutzername fehlt oder enthält Steuerzeichen",
            ));
        }
        self.imap = validate_server(self.imap)?;
        self.smtp = validate_server(self.smtp)?;
        Ok(self)
    }
}

pub(crate) fn has_control(s: &str) -> bool {
    s.chars().any(char::is_control)
}

pub(crate) fn validate_email(email: &str) -> Result<()> {
    let bad = || Error::InvalidInput("E-Mail-Adresse ist ungültig");
    if email.len() > MAX_FIELD || has_control(email) || email.contains(char::is_whitespace) {
        return Err(bad());
    }
    let (local, domain) = email.rsplit_once('@').ok_or_else(bad)?;
    if local.is_empty() || local.contains('@') || validate_host(domain).is_err() {
        return Err(bad());
    }
    Ok(())
}

/// Hostname nach RFC 1123 (ASCII; internationalisierte Namen als Punycode).
pub fn validate_host(host: &str) -> Result<()> {
    let bad = || Error::InvalidInput("Servername ist ungültig");
    if host.is_empty() || host.len() > 253 || host.ends_with('.') {
        return Err(bad());
    }
    for label in host.split('.') {
        if label.is_empty()
            || label.len() > 63
            || label.starts_with('-')
            || label.ends_with('-')
            || !label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err(bad());
        }
    }
    Ok(())
}

fn validate_server(mut s: Server) -> Result<Server> {
    s.host = s.host.trim().to_ascii_lowercase();
    validate_host(&s.host)?;
    if s.port == 0 {
        return Err(Error::InvalidInput("Port ist ungültig"));
    }
    Ok(s)
}

pub(crate) fn new_id() -> String {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("Zufallsquelle nicht verfügbar");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn from_row(r: &Row<'_>) -> rusqlite::Result<Account> {
    let sec = |i: usize| -> rusqlite::Result<Security> {
        let s: String = r.get(i)?;
        Security::parse(&s)
            .map_err(|_| rusqlite::Error::InvalidColumnType(i, s, rusqlite::types::Type::Text))
    };
    Ok(Account {
        id: r.get(0)?,
        name: r.get(1)?,
        email: r.get(2)?,
        username: r.get(3)?,
        imap: Server {
            host: r.get(4)?,
            port: r.get(5)?,
            security: sec(6)?,
        },
        smtp: Server {
            host: r.get(7)?,
            port: r.get(8)?,
            security: sec(9)?,
        },
    })
}

const COLUMNS: &str = "id, name, email, username, imap_host, imap_port, imap_security, \
                       smtp_host, smtp_port, smtp_security";

pub fn create(conn: &Connection, new: NewAccount) -> Result<Account> {
    create_with_id(conn, &new_id(), new)
}

/// Wie [`create`], mit vorgegebener Kennung (Wiederherstellen aus einer
/// Sicherung: dieselbe Kennung findet die Passwörter im Schlüsselbund
/// wieder). Nur Kennungen im Format von [`new_id`].
pub(crate) fn create_with_id(conn: &Connection, id: &str, new: NewAccount) -> Result<Account> {
    if id.len() != 32
        || !id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(Error::InvalidInput("Kontokennung ist ungültig"));
    }
    let n = new.validate()?;
    conn.execute(
        "INSERT INTO accounts (id, name, email, username, imap_host, imap_port, imap_security,
                               smtp_host, smtp_port, smtp_security)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            id,
            n.name,
            n.email,
            n.username,
            n.imap.host,
            n.imap.port,
            n.imap.security.as_str(),
            n.smtp.host,
            n.smtp.port,
            n.smtp.security.as_str()
        ],
    )?;
    get(conn, id)
}

pub fn get(conn: &Connection, id: &str) -> Result<Account> {
    conn.query_row(
        &format!("SELECT {COLUMNS} FROM accounts WHERE id = ?1"),
        [id],
        from_row,
    )
    .optional()?
    .ok_or(Error::AccountNotFound)
}

/// Reihenfolge der Konten (#150): Liste der Kennungen im Tresor.
const ORDER_KEY: &str = "mail.account_order";

fn order(conn: &Connection) -> Result<Vec<String>> {
    Ok(crate::store::get_setting(conn, ORDER_KEY)?
        .and_then(|v| serde_json::from_str::<Vec<String>>(&v).ok())
        .unwrap_or_default())
}

/// Konten in der gewählten Reihenfolge; ohne Wahl (oder für neue Konten,
/// hinten angehängt) nach Name.
pub fn list(conn: &Connection) -> Result<Vec<Account>> {
    let mut stmt = conn.prepare(&format!("SELECT {COLUMNS} FROM accounts ORDER BY name, id"))?;
    let rows = stmt.query_map([], from_row)?;
    let mut v: Vec<Account> = rows.collect::<rusqlite::Result<_>>()?;
    let o = order(conn)?;
    if !o.is_empty() {
        // Stabil: nicht eingeordnete Konten behalten die Namensfolge.
        v.sort_by_key(|a| o.iter().position(|x| *x == a.id).unwrap_or(usize::MAX));
    }
    Ok(v)
}

/// Konto in der Liste eine Stelle nach oben bzw. unten (wie bei Regeln).
pub fn reorder(conn: &Connection, id: &str, up: bool) -> Result<()> {
    let mut ids: Vec<String> = list(conn)?.into_iter().map(|a| a.id).collect();
    let i = ids
        .iter()
        .position(|x| x == id)
        .ok_or(Error::AccountNotFound)?;
    let j = if up {
        i.checked_sub(1)
    } else {
        (i + 1 < ids.len()).then_some(i + 1)
    };
    if let Some(j) = j {
        ids.swap(i, j);
        let json = serde_json::to_string(&ids).map_err(|_| Error::InvalidInput("Reihenfolge"))?;
        crate::store::set_setting(conn, ORDER_KEY, &json)?;
    }
    Ok(())
}

/// Was sich bei einer Änderung an den Serverzielen ändert.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    /// IMAP-Server, -Port oder Benutzername geändert: anderes Postfach,
    /// anderes Passwortziel.
    pub imap_target: bool,
    /// SMTP-Server, -Port oder Benutzername geändert.
    pub smtp_target: bool,
    /// Irgendeine Verbindungseinstellung geändert (auch die Verschlüsselungsart):
    /// vor dem Speichern muss die Anmeldung erneut gelingen.
    pub connection: bool,
}

fn same_target(a: &Server, b: &Server, user_a: &str, user_b: &str) -> bool {
    a.host.eq_ignore_ascii_case(&b.host) && a.port == b.port && user_a == user_b
}

pub fn changes(old: &Account, new: &NewAccount) -> Changes {
    let imap_target = !same_target(&old.imap, &new.imap, &old.username, &new.username);
    let smtp_target = !same_target(&old.smtp, &new.smtp, &old.username, &new.username);
    Changes {
        imap_target,
        smtp_target,
        connection: imap_target
            || smtp_target
            || old.imap.security != new.imap.security
            || old.smtp.security != new.smtp.security,
    }
}

/// Ändert ein Konto. Bei geändertem IMAP-Ziel gehören die lokalen Ordner
/// und Nachrichten zu einem anderen Postfach und werden in derselben
/// Transaktion verworfen; der nächste Abgleich lädt neu.
pub fn update(conn: &Connection, id: &str, new: NewAccount) -> Result<(Account, Changes)> {
    let n = new.validate()?;
    let old = get(conn, id)?;
    let ch = changes(&old, &n);
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "UPDATE accounts SET name = ?2, email = ?3, username = ?4, imap_host = ?5, imap_port = ?6,
             imap_security = ?7, smtp_host = ?8, smtp_port = ?9, smtp_security = ?10
         WHERE id = ?1",
        params![
            id,
            n.name,
            n.email,
            n.username,
            n.imap.host,
            n.imap.port,
            n.imap.security.as_str(),
            n.smtp.host,
            n.smtp.port,
            n.smtp.security.as_str()
        ],
    )?;
    if ch.imap_target {
        tx.execute("DELETE FROM folders WHERE account_id = ?1", [id])?;
    }
    tx.commit()?;
    Ok((get(conn, id)?, ch))
}

/// Was beim Löschen eines Kontos mit entfernt wird (für die Bestätigung).
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeletionSummary {
    pub messages: i64,
    pub drafts: i64,
    /// Noch nicht bestätigt gesendete Einträge im Postausgang.
    pub outbox_unsent: i64,
    /// Private OpenPGP-Schlüssel des Kontos.
    pub secret_keys: i64,
}

pub fn deletion_summary(conn: &Connection, id: &str) -> Result<DeletionSummary> {
    get(conn, id)?;
    let count = |sql: &str| -> Result<i64> { Ok(conn.query_row(sql, [id], |r| r.get(0))?) };
    Ok(DeletionSummary {
        messages: count("SELECT count(*) FROM messages WHERE account_id = ?1")?,
        drafts: count("SELECT count(*) FROM drafts WHERE account_id = ?1")?,
        outbox_unsent: count(
            "SELECT count(*) FROM outbox WHERE account_id = ?1 AND status <> 'accepted'",
        )?,
        secret_keys: count("SELECT count(*) FROM pgp_keys WHERE account_id = ?1 AND secret = 1")?,
    })
}

pub fn delete(conn: &Connection, id: &str) -> Result<()> {
    if conn.execute("DELETE FROM accounts WHERE id = ?1", [id])? == 0 {
        return Err(Error::AccountNotFound);
    }
    Ok(())
}

/// Erlaubte Abgleich-Takte in Minuten.
pub const SYNC_MINUTES: [u32; 5] = [1, 5, 10, 30, 60];

/// Abgleich-Takt und letzter erfolgreicher Abgleich eines Kontos.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncInfo {
    pub account_id: String,
    pub sync_minutes: u32,
    pub last_sync: Option<i64>,
}

pub fn sync_info(conn: &Connection) -> Result<Vec<SyncInfo>> {
    let mut st = conn.prepare("SELECT id, sync_minutes, last_sync FROM accounts ORDER BY rowid")?;
    Ok(st
        .query_map([], |r| {
            Ok(SyncInfo {
                account_id: r.get(0)?,
                sync_minutes: r.get(1)?,
                last_sync: r.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

pub fn set_sync_minutes(conn: &Connection, id: &str, minutes: u32) -> Result<()> {
    if !SYNC_MINUTES.contains(&minutes) {
        return Err(Error::InvalidInput("Abgleich-Takt ist ungültig"));
    }
    if conn.execute(
        "UPDATE accounts SET sync_minutes = ?2 WHERE id = ?1",
        rusqlite::params![id, minutes],
    )? == 0
    {
        return Err(Error::AccountNotFound);
    }
    Ok(())
}

pub fn set_last_sync(conn: &Connection, id: &str, at: i64) -> Result<()> {
    conn.execute(
        "UPDATE accounts SET last_sync = ?2 WHERE id = ?1",
        rusqlite::params![id, at],
    )?;
    Ok(())
}

/// Umfang des Mail-Abgleichs (Feature 35): neue Nachrichten nur ab diesem
/// Zeitpunkt (Unix-Sekunden); `None` = alle.
pub fn sync_since(conn: &Connection, id: &str) -> Result<Option<i64>> {
    conn.query_row("SELECT sync_since FROM accounts WHERE id = ?1", [id], |r| {
        r.get::<_, Option<i64>>(0)
    })
    .optional()?
    .ok_or(Error::AccountNotFound)
}

/// Zulässige Monate für „letzte n Monate“.
pub const SYNC_MONTHS: std::ops::RangeInclusive<u32> = 1..=120;

/// Stichtag „heute vor `months` Monaten“ (Mitternacht UTC).
pub fn since_months(now: i64, months: u32) -> Result<i64> {
    if !SYNC_MONTHS.contains(&months) {
        return Err(Error::InvalidInput("Zeitraum: 1 bis 120 Monate"));
    }
    let utc = jiff::tz::TimeZone::UTC;
    let now = jiff::Timestamp::from_second(now)
        .map_err(|_| Error::InvalidInput("Zeitangabe ist ungültig"))?;
    let day = utc
        .to_datetime(now)
        .date()
        .checked_sub(jiff::Span::new().months(i64::from(months)))
        .map_err(|_| Error::InvalidInput("Zeitangabe ist ungültig"))?;
    Ok(utc
        .to_timestamp(day.to_datetime(jiff::civil::Time::midnight()))
        .map_err(|_| Error::InvalidInput("Zeitangabe ist ungültig"))?
        .as_second())
}

pub fn set_sync_since(conn: &Connection, id: &str, since: Option<i64>) -> Result<()> {
    if since.is_some_and(|s| s < 0) {
        return Err(Error::InvalidInput("Zeitangabe ist ungültig"));
    }
    if conn.execute(
        "UPDATE accounts SET sync_since = ?2 WHERE id = ?1",
        rusqlite::params![id, since],
    )? == 0
    {
        return Err(Error::AccountNotFound);
    }
    Ok(())
}

/// Betreff verschlüsselter Nachrichten außen verbergen (`[...]`).
/// Standard aus: außen steht der volle Betreff, der Inhalt bleibt
/// verschlüsselt.
pub fn protect_subject(conn: &Connection, id: &str) -> Result<bool> {
    conn.query_row(
        "SELECT protect_subject FROM accounts WHERE id = ?1",
        [id],
        |r| r.get::<_, i64>(0),
    )
    .optional()?
    .map(|v| v == 1)
    .ok_or(Error::AccountNotFound)
}

pub fn set_protect_subject(conn: &Connection, id: &str, on: bool) -> Result<()> {
    if conn.execute(
        "UPDATE accounts SET protect_subject = ?2 WHERE id = ?1",
        rusqlite::params![id, i64::from(on)],
    )? == 0
    {
        return Err(Error::AccountNotFound);
    }
    Ok(())
}

/// Höchstlänge einer Signatur (Zeichen).
pub const MAX_SIGNATURE: usize = 4000;

/// Signatur eines Kontos (reiner Text, leer = keine).
pub fn signature(conn: &Connection, id: &str) -> Result<String> {
    conn.query_row("SELECT signature FROM accounts WHERE id = ?1", [id], |r| {
        r.get(0)
    })
    .optional()?
    .ok_or(Error::AccountNotFound)
}

/// Speichert die Signatur. Zeilenumbrüche erlaubt, sonst keine Steuerzeichen.
pub fn set_signature(conn: &Connection, id: &str, text: &str) -> Result<()> {
    let text = text.replace("\r\n", "\n");
    if text.chars().count() > MAX_SIGNATURE
        || text
            .chars()
            .any(|c| (c.is_control() && c != '\n') || crate::mime::is_bidi_control(c))
    {
        return Err(Error::InvalidInput(
            "Signatur ist zu lang oder enthält Steuerzeichen",
        ));
    }
    if conn.execute(
        "UPDATE accounts SET signature = ?2 WHERE id = ?1",
        params![id, text.trim_end()],
    )? == 0
    {
        return Err(Error::AccountNotFound);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn neu() -> NewAccount {
        NewAccount {
            name: "Test".into(),
            email: "alice@example.org".into(),
            username: "alice".into(),
            imap: Server {
                host: "imap.example.org".into(),
                port: 993,
                security: Security::Tls,
            },
            smtp: Server {
                host: "smtp.example.org".into(),
                port: 465,
                security: Security::Tls,
            },
        }
    }

    #[test]
    fn gueltiges_konto() {
        assert!(neu().validate().is_ok());
    }

    #[test]
    fn ungueltige_eingaben_abgelehnt() {
        type Aenderung = Box<dyn Fn(&mut NewAccount)>;
        let faelle: Vec<Aenderung> = vec![
            Box::new(|a| a.name = String::new()),
            Box::new(|a| a.name = "a\nb".into()),
            Box::new(|a| a.email = "ohne-at".into()),
            Box::new(|a| a.email = "a b@example.org".into()),
            Box::new(|a| a.email = "a@".into()),
            Box::new(|a| a.username = "x\r\nLOGOUT".into()),
            Box::new(|a| a.imap.host = "imap example.org".into()),
            Box::new(|a| a.imap.host = "imap.example.org/../x".into()),
            Box::new(|a| a.imap.host = "-boese.example.org".into()),
            Box::new(|a| a.imap.host = String::new()),
            Box::new(|a| a.smtp.port = 0),
        ];
        for (i, f) in faelle.iter().enumerate() {
            let mut a = neu();
            f(&mut a);
            assert!(
                a.validate().is_err(),
                "Fall {i} hätte abgelehnt werden müssen"
            );
        }
    }

    #[test]
    fn unverschluesselt_nicht_waehlbar() {
        assert!(Security::parse("plain").is_err());
        assert!(Security::parse("none").is_err());
        assert!(Security::parse("").is_err());
    }
}
