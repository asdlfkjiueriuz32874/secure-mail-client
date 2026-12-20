//! Schlüsselableitung mit Argon2id und Verpacken des Datenschlüssels.
//!
//! Aufbau: Ein zufälliger 256-Bit-Datenschlüssel (DEK) verschlüsselt die
//! Datenbank. Der DEK wird mit einem Schlüssel (KEK) verpackt, den Argon2id
//! aus dem Master-Passwort ableitet. So lässt sich das Passwort ändern, ohne
//! die Daten neu zu verschlüsseln.

use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::error::{Error, Result};

pub const KEY_LEN: usize = 32;
pub const SALT_LEN: usize = 16; // 128 Bit
pub const NONCE_LEN: usize = 24; // XChaCha20

/// Parameter für Argon2id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct KdfParams {
    /// Speicher in KiB.
    pub memory_kib: u32,
    /// Anzahl Durchläufe (t).
    pub iterations: u32,
    /// Parallelität (p).
    pub parallelism: u32,
}

impl KdfParams {
    /// Vorgabe aus dem Konzept (RFC 9106, Abschnitt 4, zweite Empfehlung):
    /// 64 MiB, t=3, p=4.
    pub const RECOMMENDED: KdfParams = KdfParams {
        memory_kib: 64 * 1024,
        iterations: 3,
        parallelism: 4,
    };

    /// Untergrenze, unter die beim Öffnen nie gegangen wird. Schützt davor,
    /// dass eine manipulierte Kopfdatei schwache Parameter vorgibt.
    pub const MINIMUM: KdfParams = KdfParams {
        memory_kib: 64 * 1024,
        iterations: 3,
        parallelism: 1,
    };

    /// Obergrenzen beim Öffnen (#180), vor jeder Speicherreservierung
    /// geprüft: Eine manipulierte Kopfdatei oder Sicherung darf weder den
    /// Speicher erschöpfen noch die Entsperrung minutenlang blockieren.
    /// Vorläufige Werte (docs/sicherheitsgrenzen.md), Messung auf den
    /// schwächsten Zielgeräten vor dem Pilot: 1 GiB Speicher, t ≤ 12,
    /// p ≤ 16 und Gesamtaufwand Speicher × Durchläufe ≤ 3 GiB (16-fache
    /// Vorgabe).
    pub const MAX_MEMORY_KIB: u32 = 1024 * 1024;
    pub const MAX_ITERATIONS: u32 = 12;
    pub const MAX_PARALLELISM: u32 = 16;
    pub const MAX_WORK_KIB: u64 = 3 * 1024 * 1024;

    pub fn validate(&self) -> Result<()> {
        let work = u64::from(self.memory_kib) * u64::from(self.iterations);
        if self.memory_kib < Self::MINIMUM.memory_kib
            || self.iterations < Self::MINIMUM.iterations
            || self.parallelism < Self::MINIMUM.parallelism
            || self.memory_kib > Self::MAX_MEMORY_KIB
            || self.iterations > Self::MAX_ITERATIONS
            || self.parallelism > Self::MAX_PARALLELISM
            || work > Self::MAX_WORK_KIB
            // Argon2 braucht mindestens 8 KiB je Bahn.
            || self.memory_kib < 8 * self.parallelism
        {
            return Err(Error::CorruptHeader);
        }
        Ok(())
    }
}

impl Default for KdfParams {
    fn default() -> Self {
        Self::RECOMMENDED
    }
}

/// Füllt einen Puffer mit Zufallsbytes aus dem Betriebssystem.
pub fn random_bytes<const N: usize>() -> Result<Zeroizing<[u8; N]>> {
    let mut buf = Zeroizing::new([0u8; N]);
    getrandom::fill(buf.as_mut()).map_err(|_| Error::Random)?;
    Ok(buf)
}

/// Leitet den Verpackungsschlüssel (KEK) aus Passwort und Salt ab.
pub fn derive_kek(
    password: &[u8],
    salt: &[u8; SALT_LEN],
    params: &KdfParams,
) -> Result<Zeroizing<[u8; KEY_LEN]>> {
    params.validate()?;
    let p = Params::new(
        params.memory_kib,
        params.iterations,
        params.parallelism,
        Some(KEY_LEN),
    )
    .map_err(|_| Error::Kdf)?;
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, p);
    let mut out = Zeroizing::new([0u8; KEY_LEN]);
    argon
        .hash_password_into(password, salt, out.as_mut())
        .map_err(|_| Error::Kdf)?;
    Ok(out)
}

/// Verschlüsselt den DEK mit dem KEK. `aad` bindet die Kopfdaten (Version,
/// Parameter, Salt) an den Schlüssel, damit sie nicht unbemerkt geändert
/// werden können.
pub fn wrap_key(
    kek: &[u8; KEY_LEN],
    dek: &[u8; KEY_LEN],
    nonce: &[u8; NONCE_LEN],
    aad: &[u8],
) -> Result<Vec<u8>> {
    let cipher = XChaCha20Poly1305::new(kek.into());
    cipher
        .encrypt(XNonce::from_slice(nonce), Payload { msg: dek, aad })
        .map_err(|_| Error::Kdf)
}

/// Entschlüsselt den DEK. Ein falscher KEK (also ein falsches Passwort) oder
/// veränderte Kopfdaten führen zu [`Error::WrongPassword`].
pub fn unwrap_key(
    kek: &[u8; KEY_LEN],
    wrapped: &[u8],
    nonce: &[u8; NONCE_LEN],
    aad: &[u8],
) -> Result<Zeroizing<[u8; KEY_LEN]>> {
    let cipher = XChaCha20Poly1305::new(kek.into());
    let plain = Zeroizing::new(
        cipher
            .decrypt(XNonce::from_slice(nonce), Payload { msg: wrapped, aad })
            .map_err(|_| Error::WrongPassword)?,
    );
    if plain.len() != KEY_LEN {
        return Err(Error::CorruptHeader);
    }
    let mut dek = Zeroizing::new([0u8; KEY_LEN]);
    dek.copy_from_slice(&plain);
    Ok(dek)
}
