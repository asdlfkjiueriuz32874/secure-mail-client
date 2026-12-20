//! Hardware-Token als zusätzlicher Entsperr-Faktor.
//!
//! Ein Faktor verpackt denselben Datenschlüssel (DEK) wie das
//! Master-Passwort, aber mit einem Schlüssel aus der Antwort eines
//! Hardware-Tokens:
//!
//! - Beim Einrichten erzeugt der Tresor eine zufällige Challenge (64 Byte)
//!   und lässt sie vom Token beantworten (z. B. HMAC-SHA1 im
//!   Challenge-Response-Slot eines YubiKey). Das Geheimnis verlässt das
//!   Gerät nie.
//! - KEK = HKDF-SHA256(Antwort, Salt, Info mit Art und Faktor-ID); der DEK
//!   wird mit XChaCha20-Poly1305 verpackt, alle übrigen Felder sind als AAD
//!   gebunden (Änderungen fallen auf).
//! - Zum Entsperren wird dieselbe Challenge gesendet; nur das eingerichtete
//!   Gerät liefert dieselbe Antwort.
//!
//! Das Master-Passwort bleibt immer gültig (Wiederherstellung). Wer das Gerät
//! kurz in der Hand hat, kann die Antwort auf die gespeicherte Challenge
//! auslesen; der Faktor schützt also wie ein Schlüssel (Besitzfaktor), nicht
//! wie eine PIN, und ist keine Zwei-Faktor-Anmeldung.
//!
//! Rollierende Challenge (#177): Nach jedem Entsperren mit dem Token wird
//! eine neue Challenge erzeugt, vom Token beantwortet und der DEK damit neu
//! verpackt ([`crate::Vault::roll_factor`]). Eine früher aufgezeichnete
//! Antwort öffnet die aktuelle Kopfdatei dann nicht mehr. Gegen eine alte
//! Kopie der Kopfdatei samt alter Antwort hilft nur die Erneuerung des
//! Datenschlüssels ([`crate::Vault::rotate_key`], #176).
//! Kommunikation mit dem Gerät liegt außerhalb dieses Moduls.

use hkdf::Hkdf;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::error::{Error, Result};
use crate::header::{hex_array, hex_decode, hex_encode};
use crate::kdf::{self, KEY_LEN, NONCE_LEN, SALT_LEN};

/// Länge der Challenge (YubiKey: HMAC-SHA1 mit bis zu 64 Byte).
pub const CHALLENGE_LEN: usize = 64;
/// Höchstzahl eingerichteter Faktoren.
pub const MAX_FACTORS: usize = 8;
const INFO: &str = "secure-mail-client/tresor/factor/v1";

/// Art des Faktors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    /// HMAC-SHA1 Challenge-Response (YubiKey OTP-Slot über PC/SC).
    #[serde(rename = "otp-chalresp")]
    OtpChallengeResponse,
    /// FIDO2/CTAP2 hmac-secret (z. B. Token2, YubiKey, Nitrokey).
    #[serde(rename = "fido2-hmac-secret")]
    Fido2HmacSecret,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Kind::OtpChallengeResponse => "otp-chalresp",
            Kind::Fido2HmacSecret => "fido2-hmac-secret",
        }
    }
}

/// Gespeicherter Faktor in `tresor.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Factor {
    pub id: String,
    pub kind: Kind,
    /// Anzeigename (vom Nutzer, z. B. „YubiKey Büro“).
    pub label: String,
    /// Kennung des Geräts (Seriennummer bzw. Credential-ID, hex), damit nur
    /// dieses Gerät gefragt wird.
    pub device: String,
    /// Slot (OTP) bzw. 0.
    pub slot: u8,
    pub challenge: String,
    pub salt: String,
    pub nonce: String,
    pub wrapped_key: String,
    /// Generation des Datenschlüssels (#176); fehlt bei älteren Einträgen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<u64>,
}

/// Was an das Gerät geht und welches Gerät gemeint ist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub id: String,
    pub kind: Kind,
    pub device: String,
    pub slot: u8,
    pub challenge: Vec<u8>,
}

/// Anzeige ohne Schlüsselmaterial.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Info {
    pub id: String,
    pub kind: Kind,
    pub label: String,
    pub device: String,
    pub slot: u8,
}

fn check_label(label: &str) -> Result<String> {
    let l = label.trim();
    if l.is_empty() || l.chars().count() > 60 || l.chars().any(char::is_control) {
        return Err(Error::InvalidValue(
            "Name des Tokens fehlt oder ist zu lang",
        ));
    }
    Ok(l.to_owned())
}

fn check_device(device: &str) -> Result<()> {
    if device.is_empty()
        || device.len() > 1024
        || !device
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return Err(Error::InvalidValue("Kennung des Tokens ist ungültig"));
    }
    Ok(())
}

fn check_response(response: &[u8]) -> Result<()> {
    // HMAC-SHA1: 20 Byte; hmac-secret: 32 Byte.
    if response.len() < 16 || response.len() > 64 {
        return Err(Error::InvalidValue(
            "Antwort des Tokens hat eine unerwartete Länge",
        ));
    }
    Ok(())
}

impl Factor {
    /// Neue Challenge für einen noch einzurichtenden Faktor.
    pub fn new_request(kind: Kind, device: &str, slot: u8) -> Result<Request> {
        check_device(device)?;
        let id = kdf::random_bytes::<8>()?;
        let challenge = kdf::random_bytes::<CHALLENGE_LEN>()?;
        Ok(Request {
            id: hex_encode(id.as_ref()),
            kind,
            device: device.to_owned(),
            slot,
            challenge: challenge.to_vec(),
        })
    }

    /// Neue Challenge für denselben Faktor (gleiche Kennung, gleiches
    /// Gerät), für die rollierende Challenge (#177).
    pub fn roll_request(&self) -> Result<Request> {
        let challenge = kdf::random_bytes::<CHALLENGE_LEN>()?;
        Ok(Request {
            id: self.id.clone(),
            kind: self.kind,
            device: self.device.clone(),
            slot: self.slot,
            challenge: challenge.to_vec(),
        })
    }

    /// Verpackt `dek` mit der Antwort des Tokens auf `req.challenge`.
    pub fn seal(
        req: &Request,
        label: &str,
        response: &[u8],
        dek: &[u8; KEY_LEN],
    ) -> Result<Factor> {
        Self::seal_for(req, label, response, dek, None)
    }

    /// Wie [`Factor::seal`], gebunden an die Generation `generation` (#176).
    pub fn seal_for(
        req: &Request,
        label: &str,
        response: &[u8],
        dek: &[u8; KEY_LEN],
        generation: Option<u64>,
    ) -> Result<Factor> {
        check_response(response)?;
        check_device(&req.device)?;
        if req.challenge.len() != CHALLENGE_LEN {
            return Err(Error::InvalidValue("Challenge hat eine unerwartete Länge"));
        }
        let salt = kdf::random_bytes::<SALT_LEN>()?;
        let nonce = kdf::random_bytes::<NONCE_LEN>()?;
        let mut f = Factor {
            id: req.id.clone(),
            kind: req.kind,
            label: check_label(label)?,
            device: req.device.clone(),
            slot: req.slot,
            challenge: hex_encode(&req.challenge),
            salt: hex_encode(salt.as_ref()),
            nonce: hex_encode(nonce.as_ref()),
            wrapped_key: String::new(),
            generation,
        };
        let kek = f.kek(response, &salt)?;
        f.wrapped_key = hex_encode(&kdf::wrap_key(&kek, dek, &nonce, &f.aad())?);
        Ok(f)
    }

    /// Entpackt den DEK. Falsche Antwort oder veränderte Felder →
    /// [`Error::WrongToken`].
    pub fn open(&self, response: &[u8]) -> Result<Zeroizing<[u8; KEY_LEN]>> {
        check_response(response)?;
        let salt: [u8; SALT_LEN] = hex_array(&self.salt)?;
        let nonce: [u8; NONCE_LEN] = hex_array(&self.nonce)?;
        let wrapped = hex_decode(&self.wrapped_key)?;
        let kek = self.kek(response, &salt)?;
        kdf::unwrap_key(&kek, &wrapped, &nonce, &self.aad()).map_err(|e| match e {
            Error::WrongPassword => Error::WrongToken,
            e => e,
        })
    }

    pub fn request(&self) -> Result<Request> {
        let challenge = hex_decode(&self.challenge)?;
        if challenge.len() != CHALLENGE_LEN {
            return Err(Error::CorruptHeader);
        }
        Ok(Request {
            id: self.id.clone(),
            kind: self.kind,
            device: self.device.clone(),
            slot: self.slot,
            challenge,
        })
    }

    pub fn info(&self) -> Info {
        Info {
            id: self.id.clone(),
            kind: self.kind,
            label: self.label.clone(),
            device: self.device.clone(),
            slot: self.slot,
        }
    }

    pub(crate) fn validate(&self) -> Result<()> {
        check_device(&self.device).map_err(|_| Error::CorruptHeader)?;
        check_label(&self.label).map_err(|_| Error::CorruptHeader)?;
        if self.id.len() != 16 || !self.id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Error::CorruptHeader);
        }
        Ok(())
    }

    fn kek(&self, response: &[u8], salt: &[u8; SALT_LEN]) -> Result<Zeroizing<[u8; KEY_LEN]>> {
        let info = format!("{INFO}|{}|{}", self.kind.as_str(), self.id);
        let mut out = Zeroizing::new([0u8; KEY_LEN]);
        Hkdf::<Sha256>::new(Some(salt), response)
            .expand(info.as_bytes(), out.as_mut())
            .map_err(|_| Error::Kdf)?;
        Ok(out)
    }

    /// Alle Felder außer dem verpackten Schlüssel (mit Generation, falls
    /// gesetzt).
    fn aad(&self) -> Vec<u8> {
        let mut aad = format!(
            "{INFO}|{}|{}|{}|{}|{}|{}|{}|{}",
            self.id,
            self.kind.as_str(),
            self.label,
            self.device,
            self.slot,
            self.challenge,
            self.salt,
            self.nonce
        );
        if let Some(g) = self.generation {
            aad.push_str(&format!("|g{g}"));
        }
        aad.into_bytes()
    }
}
