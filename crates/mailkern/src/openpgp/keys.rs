//! Bewertung von OpenPGP-Schlüsseln (RFC 9580) mit Sequoia-PGP.
//!
//! Grundlage ist Sequoias `StandardPolicy`: Sie verwirft unsichere
//! Hashverfahren (z. B. SHA-1 in Selbstsignaturen) und veraltete
//! Verfahren. Zusätzlich gilt hier:
//! - Widerruf des Hauptschlüssels sperrt jede Nutzung,
//! - abgelaufene Schlüssel sind nicht nutzbar,
//! - RSA unter 2048 Bit ist zu schwach.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use openpgp::cert::prelude::*;
use openpgp::crypto::mpi::PublicKey as Mpis;
use openpgp::policy::StandardPolicy;
use openpgp::types::{PublicKeyAlgorithm, RevocationStatus};
use sequoia_openpgp as openpgp;
use serde::Serialize;

/// Kleinste zulässige RSA-Schlüssellänge.
pub const MIN_RSA_BITS: usize = 2048;

/// Die eine Richtlinie für alle Entscheidungen.
pub fn policy() -> StandardPolicy<'static> {
    StandardPolicy::new()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    Valid,
    Revoked,
    Expired,
    /// Schwaches Verfahren oder keine Selbstsignatur, die der Richtlinie genügt.
    Weak,
}

/// Ergebnis der Bewertung, für Anzeige und Auswahl.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyInfo {
    pub fingerprint: String,
    pub user_ids: Vec<String>,
    pub emails: Vec<String>,
    pub algorithm: String,
    pub created: i64,
    pub expires: Option<i64>,
    pub status: Status,
    pub can_encrypt: bool,
    pub can_sign: bool,
    /// Gründe, warum der Schlüssel (teilweise) nicht nutzbar ist.
    pub problems: Vec<String>,
}

pub fn to_time(unix: i64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(unix.max(0) as u64)
}

fn unix(t: SystemTime) -> i64 {
    t.duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Name des Verfahrens und Prüfung der Stärke. `Err` = zu schwach.
pub fn algorithm(algo: PublicKeyAlgorithm, mpis: &Mpis) -> (String, Result<(), String>) {
    #[allow(deprecated)]
    match algo {
        PublicKeyAlgorithm::RSAEncryptSign
        | PublicKeyAlgorithm::RSAEncrypt
        | PublicKeyAlgorithm::RSASign => {
            let b = mpis.bits().unwrap_or(0);
            let name = format!("RSA {b}");
            if b < MIN_RSA_BITS {
                (
                    name,
                    Err(format!(
                        "RSA {b} Bit ist zu schwach (mindestens {MIN_RSA_BITS})."
                    )),
                )
            } else {
                (name, Ok(()))
            }
        }
        PublicKeyAlgorithm::DSA => ("DSA".into(), Err("DSA ist veraltet.".into())),
        PublicKeyAlgorithm::ElGamalEncrypt | PublicKeyAlgorithm::ElGamalEncryptSign => {
            ("ElGamal".into(), Err("ElGamal ist veraltet.".into()))
        }
        PublicKeyAlgorithm::EdDSA | PublicKeyAlgorithm::Ed25519 => ("Ed25519".into(), Ok(())),
        PublicKeyAlgorithm::Ed448 => ("Ed448".into(), Ok(())),
        PublicKeyAlgorithm::X25519 => ("X25519".into(), Ok(())),
        PublicKeyAlgorithm::X448 => ("X448".into(), Ok(())),
        PublicKeyAlgorithm::ECDH | PublicKeyAlgorithm::ECDSA => {
            use openpgp::types::Curve;
            let curve = match mpis {
                Mpis::ECDH { curve, .. } | Mpis::ECDSA { curve, .. } => curve.clone(),
                _ => return ("ECC".into(), Err("Unbekannte Kurve.".into())),
            };
            let ok = matches!(
                curve,
                Curve::Cv25519 | Curve::NistP256 | Curve::NistP384 | Curve::NistP521
            );
            let kind = if algo == PublicKeyAlgorithm::ECDH {
                "ECDH"
            } else {
                "ECDSA"
            };
            let name = format!("{kind} {curve}");
            if ok {
                (name, Ok(()))
            } else {
                (name, Err("Kurve wird nicht unterstützt.".into()))
            }
        }
        other => (
            format!("{other}"),
            Err("Verfahren wird nicht unterstützt.".into()),
        ),
    }
}

/// E-Mail-Adresse aus einer Benutzerkennung („Name <a@b>“ oder „a@b“).
pub fn email_of(uid: &str) -> Option<String> {
    let addr = match (uid.rfind('<'), uid.rfind('>')) {
        (Some(a), Some(b)) if b > a => &uid[a + 1..b],
        _ => uid.trim(),
    };
    let addr = addr.trim().to_lowercase();
    let (local, domain) = addr.rsplit_once('@')?;
    if local.is_empty()
        || domain.is_empty()
        || addr.contains(char::is_whitespace)
        || addr.len() > 254
    {
        return None;
    }
    Some(addr)
}

/// Benutzerkennungen ohne Gültigkeitsprüfung, nur zur Anzeige.
fn raw_user_ids(cert: &Cert) -> Vec<String> {
    cert.userids()
        .map(|u| crate::mime::clean_header(&String::from_utf8_lossy(u.userid().value())))
        .filter(|s| !s.is_empty())
        .take(20)
        .collect()
}

/// Bewertet einen Schlüssel zum Zeitpunkt `now` (Unix-Sekunden).
pub fn evaluate(cert: &Cert, now: i64) -> KeyInfo {
    let p = policy();
    let t = to_time(now);
    let primary = cert.primary_key().key();
    let (algorithm_name, strength) = algorithm(primary.pk_algo(), primary.mpis());
    let mut problems = Vec::new();
    if let Err(e) = &strength {
        problems.push(e.clone());
    }
    let base = KeyInfo {
        fingerprint: cert.fingerprint().to_hex(),
        user_ids: raw_user_ids(cert),
        emails: Vec::new(),
        algorithm: algorithm_name,
        created: unix(primary.creation_time()),
        expires: None,
        status: Status::Weak,
        can_encrypt: false,
        can_sign: false,
        problems: Vec::new(),
    };

    // Widerruf zuerst: Er gilt auch, wenn die Selbstsignaturen sonst nicht genügen.
    if let RevocationStatus::Revoked(_) = cert.revocation_status(&p, t) {
        problems.push("Der Schlüssel wurde widerrufen.".into());
        return KeyInfo {
            status: Status::Revoked,
            problems,
            ..base
        };
    }

    let vc = match cert.with_policy(&p, t) {
        Ok(vc) => vc,
        Err(_) => {
            problems.push(
                "Keine Selbstsignatur, die den Sicherheitsregeln genügt (z. B. SHA-1 oder veraltetes Verfahren)."
                    .into(),
            );
            return KeyInfo {
                status: Status::Weak,
                problems,
                ..base
            };
        }
    };

    let mut user_ids = Vec::new();
    let mut emails = Vec::new();
    for ua in vc.userids() {
        if let RevocationStatus::Revoked(_) = ua.revocation_status() {
            continue;
        }
        let text = crate::mime::clean_header(&String::from_utf8_lossy(ua.userid().value()));
        if text.is_empty() {
            continue;
        }
        if let Some(e) = email_of(&text) {
            emails.push(e);
        }
        user_ids.push(text);
    }
    user_ids.dedup();
    emails.sort();
    emails.dedup();
    if user_ids.is_empty() {
        problems.push("Keine gültige Benutzerkennung.".into());
    }

    let expires = vc.primary_key().key_expiration_time().map(unix);
    let status = if vc.alive().is_err() {
        problems.push("Der Schlüssel ist abgelaufen.".into());
        Status::Expired
    } else if strength.is_err() {
        Status::Weak
    } else {
        Status::Valid
    };

    let usable = status == Status::Valid;
    let strong = |k: &openpgp::packet::Key<
        openpgp::packet::key::PublicParts,
        openpgp::packet::key::UnspecifiedRole,
    >| { algorithm(k.pk_algo(), k.mpis()).1.is_ok() };
    let can_encrypt = usable
        && vc
            .keys()
            .supported()
            .alive()
            .revoked(false)
            .for_transport_encryption()
            .any(|ka| strong(ka.key()));
    let can_sign = usable
        && vc
            .keys()
            .supported()
            .alive()
            .revoked(false)
            .for_signing()
            .any(|ka| strong(ka.key()));
    if usable && !can_encrypt {
        problems.push("Kein gültiger Unterschlüssel zum Verschlüsseln.".into());
    }

    KeyInfo {
        user_ids,
        emails,
        expires,
        status,
        can_encrypt,
        can_sign,
        problems,
        ..base
    }
}
