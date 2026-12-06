//! Schlüsselablage im Tresor.
//!
//! - Öffentliche Schlüssel (Kontakte) gelten für alle Konten.
//! - Private Schlüssel gehören zu genau einem Konto (Kontotrennung). Eine
//!   eigene Passphrase wird beim Import einmalig entfernt; geschützt sind sie
//!   danach durch den Tresor (SQLCipher).
//! - Ein erneuter Import wird mit dem vorhandenen Schlüssel zusammengeführt
//!   (Vereinigung der Signaturen). Ein Widerruf geht dabei nie verloren.

use openpgp::cert::prelude::*;
use openpgp::crypto::Password;
use openpgp::packet::{Key, Packet, key};
use openpgp::parse::Parse;
use openpgp::serialize::SerializeInto;
use rusqlite::{Connection, OptionalExtension, params};
use sequoia_openpgp as openpgp;
use serde::Serialize;
use zeroize::Zeroizing;

use super::keys::{self, KeyInfo, Status};
use crate::error::{Error, Result};

/// Größte Importdatei.
pub const MAX_IMPORT: usize = 1024 * 1024;
/// Höchstzahl an Schlüsseln je Import.
pub const MAX_KEYS_PER_IMPORT: usize = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ImportAction {
    Added,
    Updated,
    Unchanged,
    Rejected,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportResult {
    pub fingerprint: Option<String>,
    pub action: ImportAction,
    pub secret: bool,
    pub info: Option<KeyInfo>,
    pub message: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredKey {
    #[serde(flatten)]
    pub info: KeyInfo,
    pub secret: bool,
    pub account_id: Option<String>,
}

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn corrupt() -> Error {
    Error::InvalidKey("gespeicherter Schlüssel ist beschädigt")
}

fn parse_cert(data: &[u8]) -> Result<Cert> {
    Cert::from_bytes(data).map_err(|_| corrupt())
}

/// Bytes zum Speichern: mit privaten Teilen nur, wenn `secret`.
fn to_bytes(cert: &Cert, secret: bool) -> Result<Zeroizing<Vec<u8>>> {
    let v = if secret {
        cert.as_tsk().to_vec()
    } else {
        cert.to_vec()
    };
    v.map(Zeroizing::new)
        .map_err(|_| Error::InvalidKey("Schlüssel kann nicht gespeichert werden"))
}

/// Entfernt eine Passphrase von allen privaten Teilen.
fn remove_passphrase(cert: Cert, passphrase: Option<&str>) -> Result<Cert> {
    let encrypted: Vec<Key<key::SecretParts, key::UnspecifiedRole>> = cert
        .keys()
        .secret()
        .filter(|ka| !ka.key().has_unencrypted_secret())
        .map(|ka| ka.key().clone())
        .collect();
    if encrypted.is_empty() {
        return Ok(cert);
    }
    let pw = Password::from(passphrase.ok_or(Error::PassphraseRequired)?);
    let primary_fpr = cert.fingerprint();
    let mut packets: Vec<Packet> = Vec::new();
    for k in encrypted {
        let is_primary = k.fingerprint() == primary_fpr;
        let k = k.decrypt_secret(&pw).map_err(|_| Error::WrongPassphrase)?;
        packets.push(if is_primary {
            k.role_into_primary().into()
        } else {
            k.role_into_subordinate().into()
        });
    }
    cert.insert_packets(packets)
        .map(|(c, _)| c)
        .map_err(|_| Error::InvalidKey("privater Schlüssel kann nicht übernommen werden"))
}

type Existing = (bool, Vec<u8>, Option<String>);

fn existing(conn: &Connection, fpr: &str) -> Result<Option<Existing>> {
    Ok(conn
        .query_row(
            "SELECT secret, data, account_id FROM pgp_keys WHERE fingerprint = ?1",
            [fpr],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?)
}

fn store(
    conn: &Connection,
    info: &KeyInfo,
    secret: bool,
    data: &[u8],
    account: Option<&str>,
) -> Result<()> {
    conn.execute(
        "INSERT INTO pgp_keys (fingerprint, account_id, secret, data) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(fingerprint) DO UPDATE SET account_id = excluded.account_id,
             secret = excluded.secret, data = excluded.data, imported = unixepoch()",
        params![info.fingerprint, account, secret, data],
    )?;
    conn.execute(
        "DELETE FROM pgp_key_emails WHERE fingerprint = ?1",
        [&info.fingerprint],
    )?;
    // Index auch für widerrufene oder unsichere Schlüssel (deren gültige
    // Adressen leer sind), damit der Versand den Grund nennen kann. Ob ein
    // Schlüssel nutzbar ist, entscheidet immer `keys::evaluate`.
    let mut emails: Vec<String> = info
        .user_ids
        .iter()
        .filter_map(|u| keys::email_of(u))
        .chain(info.emails.iter().cloned())
        .collect();
    emails.sort();
    emails.dedup();
    for e in &emails {
        conn.execute(
            "INSERT OR IGNORE INTO pgp_key_emails (fingerprint, email) VALUES (?1, ?2)",
            params![info.fingerprint, e],
        )?;
    }
    Ok(())
}

/// Importiert Schlüssel (ASCII oder binär). Private Schlüssel werden dem
/// Konto `account` zugeordnet; ohne Konto werden sie abgelehnt.
pub fn import(
    conn: &mut Connection,
    data: &[u8],
    passphrase: Option<&str>,
    account: Option<&str>,
) -> Result<Vec<ImportResult>> {
    import_at(conn, data, passphrase, account, now())
}

pub fn import_at(
    conn: &mut Connection,
    data: &[u8],
    passphrase: Option<&str>,
    account: Option<&str>,
    now: i64,
) -> Result<Vec<ImportResult>> {
    if data.is_empty() || data.len() > MAX_IMPORT {
        return Err(Error::InvalidKey(
            "Datei ist leer oder zu groß (höchstens 1 MB)",
        ));
    }
    if let Some(a) = account {
        crate::account::get(conn, a)?;
    }
    let parser = CertParser::from_bytes(data)
        .map_err(|_| Error::InvalidKey("keine OpenPGP-Schlüssel erkannt"))?;
    let parsed: Vec<_> = parser.take(MAX_KEYS_PER_IMPORT + 1).collect();
    if parsed.is_empty() || parsed.iter().all(|r| r.is_err()) {
        return Err(Error::InvalidKey("keine OpenPGP-Schlüssel erkannt"));
    }
    if parsed.len() > MAX_KEYS_PER_IMPORT {
        return Err(Error::InvalidKey(
            "zu viele Schlüssel in einer Datei (höchstens 50)",
        ));
    }

    let tx = conn.transaction()?;
    let results = import_parsed(&tx, parsed, passphrase, account, now)?;
    tx.commit()?;
    Ok(results)
}

/// Import innerhalb einer laufenden Transaktion des Aufrufers (z. B. beim
/// Wiederherstellen einer Sicherung). Bei einem Fehler verwirft der Aufrufer
/// die Transaktion.
pub fn import_tx(
    conn: &Connection,
    data: &[u8],
    account: Option<&str>,
    now: i64,
) -> Result<Vec<ImportResult>> {
    if data.is_empty() || data.len() > MAX_IMPORT {
        return Err(Error::InvalidKey(
            "Datei ist leer oder zu groß (höchstens 1 MB)",
        ));
    }
    if let Some(a) = account {
        crate::account::get(conn, a)?;
    }
    let parser = CertParser::from_bytes(data)
        .map_err(|_| Error::InvalidKey("keine OpenPGP-Schlüssel erkannt"))?;
    let parsed: Vec<_> = parser.take(MAX_KEYS_PER_IMPORT + 1).collect();
    if parsed.is_empty() || parsed.len() > MAX_KEYS_PER_IMPORT {
        return Err(Error::InvalidKey("keine OpenPGP-Schlüssel erkannt"));
    }
    import_parsed(conn, parsed, None, account, now)
}

fn import_parsed(
    tx: &Connection,
    parsed: Vec<sequoia_openpgp::Result<Cert>>,
    passphrase: Option<&str>,
    account: Option<&str>,
    now: i64,
) -> Result<Vec<ImportResult>> {
    let mut results = Vec::new();
    for item in parsed {
        let rejected = |msg: &str| ImportResult {
            fingerprint: None,
            action: ImportAction::Rejected,
            secret: false,
            info: None,
            message: Some(msg.to_owned()),
        };
        let Ok(cert) = item else {
            results.push(rejected("Schlüssel ist beschädigt und wurde übersprungen."));
            continue;
        };
        let secret = cert.is_tsk();
        if secret && account.is_none() {
            results.push(rejected("Privater Schlüssel: bitte ein Konto zuordnen."));
            continue;
        }
        let cert = if secret {
            // Ganz oder gar nicht: der Aufrufer verwirft die Transaktion.
            remove_passphrase(cert, passphrase)?
        } else {
            cert
        };
        let fpr = cert.fingerprint().to_hex();

        let (merged, was_secret, old_account, old_data) = match existing(tx, &fpr)? {
            None => (cert, false, None, None),
            Some((old_secret, old_data, old_account)) => {
                let old_data = Zeroizing::new(old_data);
                let old = parse_cert(&old_data)?;
                let m = old.merge_public_and_secret(cert).map_err(|_| {
                    Error::InvalidKey("Schlüssel kann nicht zusammengeführt werden")
                })?;
                (m, old_secret, old_account, Some(old_data))
            }
        };
        if was_secret && secret && old_account.as_deref() != account {
            results.push(rejected(
                "Dieser private Schlüssel gehört bereits zu einem anderen Konto.",
            ));
            continue;
        }
        let keep_secret = secret || was_secret;
        let target_account = if was_secret {
            old_account.clone()
        } else if secret {
            account.map(str::to_owned)
        } else {
            None
        };
        let info = keys::evaluate(&merged, now);
        let bytes = to_bytes(&merged, keep_secret)?;
        let action = match &old_data {
            None => ImportAction::Added,
            Some(old) if **old == *bytes => ImportAction::Unchanged,
            Some(_) => ImportAction::Updated,
        };
        if action != ImportAction::Unchanged {
            store(tx, &info, keep_secret, &bytes, target_account.as_deref())?;
        }
        results.push(ImportResult {
            fingerprint: Some(fpr),
            action,
            secret,
            info: Some(info),
            message: None,
        });
    }
    Ok(results)
}

/// Gespeicherte Zeile: privat?, Daten, Konto.
type Row = (bool, Zeroizing<Vec<u8>>, Option<String>);

fn rows(conn: &Connection, sql: &str, p: &[&dyn rusqlite::ToSql]) -> Result<Vec<Row>> {
    let mut st = conn.prepare(sql)?;
    let v = st
        .query_map(p, |r| {
            Ok((
                r.get::<_, bool>(0)?,
                Zeroizing::new(r.get::<_, Vec<u8>>(1)?),
                r.get::<_, Option<String>>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(v)
}

pub fn list(conn: &Connection) -> Result<Vec<StoredKey>> {
    list_at(conn, now())
}

pub fn list_at(conn: &Connection, now: i64) -> Result<Vec<StoredKey>> {
    rows(
        conn,
        "SELECT secret, data, account_id FROM pgp_keys ORDER BY imported DESC, fingerprint",
        &[],
    )?
    .into_iter()
    .map(|(secret, data, account_id)| {
        Ok(StoredKey {
            info: keys::evaluate(&parse_cert(&data)?, now),
            secret,
            account_id,
        })
    })
    .collect()
}

/// Gültigkeit neu erzeugter Schlüssel (danach verlängern oder neu erzeugen).
pub const GENERATED_VALIDITY_YEARS: u64 = 3;
/// Mindestlänge der Passphrase beim Export privater Schlüssel.
pub const MIN_EXPORT_PASSPHRASE: usize = 12;

/// Erzeugt ein neues Schlüsselpaar für ein Konto (Ed25519/Cv25519, über
/// Sequoia; Hauptschlüssel nur zum Beglaubigen, Unterschlüssel zum Signieren
/// und Verschlüsseln) mit der Kontoadresse als Benutzerkennung. Im Tresor
/// ohne eigene Passphrase gespeichert (der Tresor ist verschlüsselt).
pub fn generate(conn: &mut Connection, account: &str, now: i64) -> Result<KeyInfo> {
    let acc = crate::account::get(conn, account)?;
    let email = keys::email_of(&acc.email)
        .ok_or(Error::InvalidInput("Konto ohne gültige E-Mail-Adresse"))?;
    let name: String = acc
        .name
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '<' | '>' | '(' | ')'))
        .take(100)
        .collect();
    let uid = if name.trim().is_empty() {
        format!("<{email}>")
    } else {
        format!("{} <{email}>", name.trim())
    };
    let (cert, _revocation) = CertBuilder::general_purpose(Some(uid))
        .set_cipher_suite(CipherSuite::Cv25519)
        .set_creation_time(keys::to_time(now))
        .set_validity_period(std::time::Duration::from_secs(
            GENERATED_VALIDITY_YEARS * 365 * 86_400,
        ))
        .generate()
        .map_err(|_| Error::InvalidKey("Schlüssel konnte nicht erzeugt werden"))?;
    let data = Zeroizing::new(
        cert.as_tsk()
            .to_vec()
            .map_err(|_| Error::InvalidKey("Schlüssel konnte nicht erzeugt werden"))?,
    );
    let tx = conn.transaction()?;
    let res = import_tx(&tx, &data, Some(account), now)?;
    tx.commit()?;
    res.into_iter()
        .find_map(|r| r.info)
        .ok_or(Error::InvalidKey("Schlüssel konnte nicht erzeugt werden"))
}

fn stored_cert(conn: &Connection, fingerprint: &str) -> Result<(Cert, bool)> {
    let (secret, data, _) = existing(conn, fingerprint)?.ok_or(Error::NotFound)?;
    let data = Zeroizing::new(data);
    Ok((parse_cert(&data)?, secret))
}

/// Öffentlicher Schlüssel als ASCII-Armor (ohne private Teile).
pub fn export_public(conn: &Connection, fingerprint: &str) -> Result<Vec<u8>> {
    let (cert, _) = stored_cert(conn, fingerprint)?;
    cert.armored()
        .to_vec()
        .map_err(|_| Error::InvalidKey("Export fehlgeschlagen"))
}

/// Öffentlicher Schlüssel binär (ohne private Teile), z. B. für vCard KEY.
pub fn export_public_binary(conn: &Connection, fingerprint: &str) -> Result<Vec<u8>> {
    use sequoia_openpgp::serialize::SerializeInto;
    let (cert, _) = stored_cert(conn, fingerprint)?;
    cert.to_vec()
        .map_err(|_| Error::InvalidKey("Export fehlgeschlagen"))
}

/// Privater Schlüssel als ASCII-Armor, alle privaten Teile mit der
/// Passphrase verschlüsselt (Sequoia, S2K). Ohne ausreichend lange
/// Passphrase kein Export.
pub fn export_secret(
    conn: &Connection,
    fingerprint: &str,
    passphrase: &str,
) -> Result<Zeroizing<Vec<u8>>> {
    if passphrase.chars().count() < MIN_EXPORT_PASSPHRASE {
        return Err(Error::InvalidInput(
            "Die Passphrase für den Export muss mindestens 12 Zeichen haben",
        ));
    }
    let (cert, secret) = stored_cert(conn, fingerprint)?;
    if !secret {
        return Err(Error::InvalidInput(
            "Zu diesem Schlüssel gibt es keinen privaten Teil",
        ));
    }
    let pw = Password::from(passphrase);
    let primary_fpr = cert.fingerprint();
    let mut packets: Vec<Packet> = Vec::new();
    for ka in cert.keys().secret() {
        let k = ka.key().clone();
        let is_primary = k.fingerprint() == primary_fpr;
        let k = k
            .encrypt_secret(&pw)
            .map_err(|_| Error::InvalidKey("Export fehlgeschlagen"))?;
        packets.push(if is_primary {
            k.role_into_primary().into()
        } else {
            k.role_into_subordinate().into()
        });
    }
    let (cert, _) = cert
        .insert_packets(packets)
        .map_err(|_| Error::InvalidKey("Export fehlgeschlagen"))?;
    if cert
        .keys()
        .secret()
        .any(|ka| ka.key().has_unencrypted_secret())
    {
        return Err(Error::InvalidKey("Export fehlgeschlagen"));
    }
    Ok(Zeroizing::new(
        cert.as_tsk()
            .armored()
            .to_vec()
            .map_err(|_| Error::InvalidKey("Export fehlgeschlagen"))?,
    ))
}

pub fn delete(conn: &Connection, fingerprint: &str) -> Result<()> {
    if conn.execute("DELETE FROM pgp_keys WHERE fingerprint = ?1", [fingerprint])? == 0 {
        return Err(Error::NotFound);
    }
    Ok(())
}

/// Schlüssel zum Verschlüsseln an `email`: der neueste nutzbare.
pub fn encryption_key(conn: &Connection, email: &str, now: i64) -> Result<Option<(Cert, KeyInfo)>> {
    let email = email.trim().to_lowercase();
    let mut best: Option<(Cert, KeyInfo)> = None;
    for (_, data, _) in rows(
        conn,
        "SELECT k.secret, k.data, k.account_id FROM pgp_keys k
         JOIN pgp_key_emails e ON e.fingerprint = k.fingerprint WHERE e.email = ?1",
        &[&email],
    )? {
        let cert = parse_cert(&data)?.strip_secret_key_material();
        let info = keys::evaluate(&cert, now);
        if info.can_encrypt
            && info.emails.contains(&email)
            && best.as_ref().is_none_or(|(_, b)| info.created > b.created)
        {
            best = Some((cert, info));
        }
    }
    Ok(best)
}

/// Privater Schlüssel eines Kontos zum Signieren (der neueste nutzbare).
pub fn signing_key(conn: &Connection, account: &str, now: i64) -> Result<Option<(Cert, KeyInfo)>> {
    let mut best: Option<(Cert, KeyInfo)> = None;
    for cert in secret_keys(conn, account)? {
        let info = keys::evaluate(&cert, now);
        if info.status == Status::Valid
            && info.can_sign
            && best.as_ref().is_none_or(|(_, b)| info.created > b.created)
        {
            best = Some((cert, info));
        }
    }
    Ok(best)
}

/// Alle privaten Schlüssel eines Kontos (zum Entschlüsseln, auch abgelaufene).
pub fn secret_keys(conn: &Connection, account: &str) -> Result<Vec<Cert>> {
    rows(
        conn,
        "SELECT secret, data, account_id FROM pgp_keys WHERE account_id = ?1 AND secret = 1",
        &[&account],
    )?
    .into_iter()
    .map(|(_, d, _)| parse_cert(&d))
    .collect()
}

/// Alle Schlüssel ohne private Teile (zum Prüfen von Signaturen).
pub fn public_keys(conn: &Connection) -> Result<Vec<Cert>> {
    rows(conn, "SELECT secret, data, account_id FROM pgp_keys", &[])?
        .into_iter()
        .map(|(_, d, _)| Ok(parse_cert(&d)?.strip_secret_key_material()))
        .collect()
}

/// Warum für einen Empfänger kein nutzbarer Schlüssel vorhanden ist.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum KeyProblem {
    /// Kein Schlüssel mit dieser Adresse.
    Missing,
    /// Schlüssel oder Benutzerkennung widerrufen.
    Revoked,
    Expired,
    /// Unsicheres Verfahren oder ungenügende Selbstsignatur.
    Weak,
    /// Gültig, aber ohne Unterschlüssel zum Verschlüsseln.
    NoEncryption,
}

/// Schlüsselstatus eines Empfängers (für Oberfläche und Versandsperre).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecipientKey {
    pub email: String,
    /// Gewählter Schlüssel, wenn nutzbar.
    pub fingerprint: Option<String>,
    pub problem: Option<KeyProblem>,
}

/// Schlüssel für einen Empfänger: der neueste nutzbare, sonst der Grund,
/// warum keiner nutzbar ist (Grund des neuesten vorhandenen Schlüssels).
pub fn recipient_key(
    conn: &Connection,
    email: &str,
    now: i64,
) -> Result<(RecipientKey, Option<Cert>)> {
    let email = email.trim().to_lowercase();
    if let Some((cert, info)) = encryption_key(conn, &email, now)? {
        return Ok((
            RecipientKey {
                email,
                fingerprint: Some(info.fingerprint),
                problem: None,
            },
            Some(cert),
        ));
    }
    let mut newest: Option<KeyInfo> = None;
    for (_, data, _) in rows(
        conn,
        "SELECT k.secret, k.data, k.account_id FROM pgp_keys k
         JOIN pgp_key_emails e ON e.fingerprint = k.fingerprint WHERE e.email = ?1",
        &[&email],
    )? {
        let info = keys::evaluate(&parse_cert(&data)?, now);
        if newest.as_ref().is_none_or(|n| info.created > n.created) {
            newest = Some(info);
        }
    }
    let problem = match newest {
        None => KeyProblem::Missing,
        Some(i) => match i.status {
            Status::Revoked => KeyProblem::Revoked,
            Status::Expired => KeyProblem::Expired,
            Status::Weak => KeyProblem::Weak,
            // Gültig, aber die Adresse gehört nicht (mehr) dazu: Benutzerkennung widerrufen.
            Status::Valid if !i.emails.contains(&email) => KeyProblem::Revoked,
            Status::Valid => KeyProblem::NoEncryption,
        },
    };
    Ok((
        RecipientKey {
            email,
            fingerprint: None,
            problem: Some(problem),
        },
        None,
    ))
}

/// Eigene Schlüssel eines Kontos für den Versand.
#[derive(Clone, Debug, Default)]
pub struct OwnKeys {
    /// Zum Signieren (mit privaten Teilen).
    pub signer: Option<Cert>,
    /// Zum Verschlüsseln an sich selbst (nur öffentlicher Teil).
    pub encrypt: Option<Cert>,
}

pub fn own_keys(conn: &Connection, account: &str, now: i64) -> Result<OwnKeys> {
    let signer = signing_key(conn, account, now)?.map(|(c, _)| c);
    let mut encrypt: Option<(Cert, KeyInfo)> = None;
    for cert in secret_keys(conn, account)? {
        let info = keys::evaluate(&cert, now);
        if info.status == Status::Valid
            && info.can_encrypt
            && encrypt
                .as_ref()
                .is_none_or(|(_, b)| info.created > b.created)
        {
            encrypt = Some((cert.strip_secret_key_material(), info));
        }
    }
    Ok(OwnKeys {
        signer,
        encrypt: encrypt.map(|(c, _)| c),
    })
}
