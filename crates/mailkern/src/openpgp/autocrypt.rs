//! Autocrypt (Level 1, <https://autocrypt.org/level1.html>).
//!
//! - Senden: Kopfzeile `Autocrypt: addr=…; keydata=…` mit dem eigenen
//!   öffentlichen Schlüssel, wenn das Konto einen gültigen eigenen Schlüssel
//!   hat und die Einstellung an ist (Standard an).
//! - Empfangen: Ein angebotener Schlüssel wird nur erkannt und angezeigt.
//!   Übernommen wird er erst nach ausdrücklicher Bestätigung des Nutzers;
//!   nie automatisch und nie anstelle eines vorhandenen Schlüssels (keine
//!   stille Schlüsselersetzung durch gefälschte Absender).
//!
//! Vertrauensgrenze: Kopfzeilen stammen vom Absender. Geprüft wird: genau
//! eine Autocrypt-Kopfzeile, `addr` gleich der einzigen Absenderadresse,
//! keine unbekannten kritischen Attribute, Schlüsseldaten höchstens
//! [`MAX_KEYDATA`] Bytes, ein einziger gültiger Schlüssel mit dieser Adresse
//! in einer Benutzerkennung und Verschlüsselungsfähigkeit.

use base64::Engine as _;
use mail_parser::{HeaderValue, MessageParser};
use rusqlite::{Connection, OptionalExtension, params};
use sequoia_openpgp::Cert;
use sequoia_openpgp::parse::Parse;
use sequoia_openpgp::serialize::SerializeInto;
use serde::Serialize;

use super::keys::{self, Status};
use crate::error::{Error, Result};

/// Höchstgröße der Schlüsseldaten (dekodiert).
pub const MAX_KEYDATA: usize = 64 * 1024;
const SETTING: &str = "autocrypt_send";

/// Von einer Nachricht angebotener Schlüssel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Offer {
    pub email: String,
    pub fingerprint: String,
    /// Schlüssel liegt schon im Schlüsselbund.
    pub known: bool,
    /// Für die Adresse gibt es schon einen anderen Schlüssel.
    pub other_key: bool,
    #[serde(skip)]
    pub data: Vec<u8>,
}

/// Einstellung „Autocrypt-Kopfzeile senden“ (Standard an).
pub fn enabled(conn: &Connection) -> Result<bool> {
    Ok(conn
        .query_row(
            "SELECT value FROM settings WHERE key = ?1",
            [SETTING],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .is_none_or(|v| v != "0"))
}

pub fn set_enabled(conn: &Connection, on: bool) -> Result<()> {
    conn.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2)
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        params![SETTING, if on { "1" } else { "0" }],
    )?;
    Ok(())
}

/// Wert der Kopfzeile für den eigenen öffentlichen Schlüssel. Die
/// Base64-Daten sind mit Leerzeichen gegliedert (Autocrypt erlaubt
/// Faltungen), damit die Zeilen beim Falten kurz bleiben.
pub fn header_value(email: &str, own: &Cert) -> Result<String> {
    let public = own
        .clone()
        .strip_secret_key_material()
        .to_vec()
        .map_err(|_| Error::InvalidKey("Autocrypt-Schlüssel nicht erzeugbar"))?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(public);
    let folded: Vec<&str> = b64
        .as_bytes()
        .chunks(72)
        .map(|c| std::str::from_utf8(c).unwrap_or(""))
        .collect();
    // Jede Zeile höchstens 78 Zeichen (RFC 5322): Schlüsseldaten beginnen
    // auf einer Folgezeile.
    Ok(format!(
        "addr={email}; keydata=\r\n {}",
        folded.join("\r\n ")
    ))
}

/// Setzt die Kopfzeile vor eine fertige Nachricht (äußere Kopfzeilen; bei
/// signierten oder verschlüsselten Nachrichten nicht Teil des geschützten
/// Inhalts, wie von Autocrypt vorgesehen).
pub fn prepend(raw: Vec<u8>, value: &str) -> Vec<u8> {
    let mut out = format!("Autocrypt: {value}\r\n").into_bytes();
    out.extend(raw);
    out
}

fn sender(m: &mail_parser::Message<'_>) -> Option<String> {
    let from = m.from()?;
    let mut it = from.iter();
    let first = it.next()?;
    if it.next().is_some() {
        return None;
    }
    keys::email_of(first.address()?)
}

/// Erkennt einen angebotenen Schlüssel. `None`, wenn keiner oder keiner,
/// der alle Prüfungen besteht.
pub fn offer(conn: &Connection, raw: &[u8], now: i64) -> Result<Option<Offer>> {
    let Some(m) = MessageParser::default().parse_headers(raw) else {
        return Ok(None);
    };
    let Some(from) = sender(&m) else {
        return Ok(None);
    };
    let values: Vec<String> = m
        .headers()
        .iter()
        .filter(|h| h.name().eq_ignore_ascii_case("Autocrypt"))
        .filter_map(|h| match h.value() {
            HeaderValue::Text(t) => Some(t.to_string()),
            _ => None,
        })
        .collect();
    if values.len() != 1 {
        return Ok(None);
    }
    let Some(data) = parse_value(&values[0], &from) else {
        return Ok(None);
    };
    let Ok(cert) = Cert::from_bytes(&data) else {
        return Ok(None);
    };
    let info = keys::evaluate(&cert, now);
    if info.status != Status::Valid || !info.can_encrypt || !info.emails.contains(&from) {
        return Ok(None);
    }
    // Nur öffentliche Schlüssel annehmen.
    if cert.is_tsk() {
        return Ok(None);
    }
    let fpr = info.fingerprint.clone();
    let known: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM pgp_keys WHERE fingerprint = ?1)",
        [&fpr],
        |r| r.get(0),
    )?;
    let other_key: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM pgp_key_emails WHERE email = ?1 AND fingerprint <> ?2)",
        params![from, fpr],
        |r| r.get(0),
    )?;
    Ok(Some(Offer {
        email: from,
        fingerprint: fpr,
        known,
        other_key,
        data,
    }))
}

/// Zerlegt `attr=wert; …`. Unbekannte Attribute ohne führendes `_` sind
/// kritisch: dann wird die Kopfzeile verworfen.
fn parse_value(v: &str, from: &str) -> Option<Vec<u8>> {
    let mut addr = None;
    let mut keydata = None;
    for part in v.split(';') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let (k, val) = part.split_once('=')?;
        match k.trim().to_ascii_lowercase().as_str() {
            "addr" => addr = Some(val.trim().to_lowercase()),
            "keydata" => keydata = Some(val),
            "prefer-encrypt" => {}
            k if k.starts_with('_') => {}
            _ => return None,
        }
    }
    if addr.as_deref() != Some(from) {
        return None;
    }
    let compact: String = keydata?.chars().filter(|c| !c.is_whitespace()).collect();
    if compact.len() > MAX_KEYDATA * 4 / 3 + 4 {
        return None;
    }
    let data = base64::engine::general_purpose::STANDARD
        .decode(compact)
        .ok()?;
    (data.len() <= MAX_KEYDATA).then_some(data)
}

/// Übernimmt den angebotenen Schlüssel nach Bestätigung. Nur, wenn für die
/// Adresse noch kein anderer Schlüssel vorhanden ist.
pub fn accept(conn: &mut Connection, raw: &[u8], now: i64) -> Result<keys::KeyInfo> {
    let o = offer(conn, raw, now)?.ok_or(Error::InvalidKey(
        "Diese Nachricht bietet keinen gültigen Autocrypt-Schlüssel an",
    ))?;
    if o.other_key {
        return Err(Error::InvalidInput(
            "Für diese Adresse gibt es schon einen anderen Schlüssel; bitte in den Einstellungen prüfen",
        ));
    }
    let tx = conn.transaction()?;
    let res = super::keystore::import_tx(&tx, &o.data, None, now)?;
    tx.commit()?;
    res.into_iter()
        .find_map(|r| r.info)
        .ok_or(Error::InvalidKey(
            "Schlüssel konnte nicht übernommen werden",
        ))
}
