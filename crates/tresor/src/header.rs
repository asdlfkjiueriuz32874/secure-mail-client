//! Kopfdatei des Tresors (`tresor.json`).
//!
//! Enthält nur öffentliche Parameter und den verpackten Datenschlüssel,
//! keine Nutzerdaten und nichts, was ohne Passwort verwertbar wäre.

use std::fs;
use std::io::Write;
use std::path::Path;

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::error::{Error, Result};
use crate::kdf::{self, KEY_LEN, KdfParams, NONCE_LEN, SALT_LEN};

pub const HEADER_FILE: &str = "tresor.json";
const FORMAT: &str = "secure-mail-client/tresor";
const VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Header {
    pub format: String,
    pub version: u32,
    pub kdf: KdfParams,
    pub salt: String,
    pub nonce: String,
    pub wrapped_key: String,
    /// Weitere Faktoren (Hardware-Token), die denselben Datenschlüssel
    /// verpacken. Optional, damit ältere Kopfdateien gültig bleiben.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub factors: Vec<crate::factor::Factor>,
}

impl Header {
    /// Erzeugt eine neue Kopfdatei, die `dek` mit einem aus `password`
    /// abgeleiteten Schlüssel verpackt.
    pub fn seal(password: &[u8], dek: &[u8; KEY_LEN], params: KdfParams) -> Result<Header> {
        let salt = kdf::random_bytes::<SALT_LEN>()?;
        let nonce = kdf::random_bytes::<NONCE_LEN>()?;
        let mut header = Header {
            format: FORMAT.to_owned(),
            version: VERSION,
            kdf: params,
            salt: hex_encode(salt.as_ref()),
            nonce: hex_encode(nonce.as_ref()),
            wrapped_key: String::new(),
            factors: Vec::new(),
        };
        let kek = kdf::derive_kek(password, &salt, &params)?;
        let wrapped = kdf::wrap_key(&kek, dek, &nonce, &header.aad())?;
        header.wrapped_key = hex_encode(&wrapped);
        Ok(header)
    }

    /// Entpackt den Datenschlüssel. Falsches Passwort → [`Error::WrongPassword`].
    pub fn open(&self, password: &[u8]) -> Result<Zeroizing<[u8; KEY_LEN]>> {
        self.check()?;
        let salt: [u8; SALT_LEN] = hex_array(&self.salt)?;
        let nonce: [u8; NONCE_LEN] = hex_array(&self.nonce)?;
        let wrapped = hex_decode(&self.wrapped_key)?;
        let kek = kdf::derive_kek(password, &salt, &self.kdf)?;
        kdf::unwrap_key(&kek, &wrapped, &nonce, &self.aad())
    }

    fn check(&self) -> Result<()> {
        if self.format != FORMAT || self.version != VERSION {
            return Err(Error::CorruptHeader);
        }
        if self.factors.len() > crate::factor::MAX_FACTORS {
            return Err(Error::CorruptHeader);
        }
        let mut ids: Vec<&str> = Vec::new();
        for f in &self.factors {
            f.validate()?;
            if ids.contains(&f.id.as_str()) {
                return Err(Error::CorruptHeader);
            }
            ids.push(&f.id);
        }
        self.kdf.validate()
    }

    /// Zusätzliche authentifizierte Daten: alle Felder außer dem Schlüssel.
    fn aad(&self) -> Vec<u8> {
        format!(
            "{}|{}|{}|{}|{}|{}|{}",
            self.format,
            self.version,
            self.kdf.memory_kib,
            self.kdf.iterations,
            self.kdf.parallelism,
            self.salt,
            self.nonce
        )
        .into_bytes()
    }

    pub fn load(dir: &Path) -> Result<Header> {
        let path = dir.join(HEADER_FILE);
        let data = match fs::read(&path) {
            Ok(d) => d,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(Error::NotFound),
            Err(e) => return Err(e.into()),
        };
        let header: Header = serde_json::from_slice(&data).map_err(|_| Error::CorruptHeader)?;
        header.check()?;
        Ok(header)
    }

    /// Schreibt die Kopfdatei atomar (temporäre Datei + Umbenennen).
    pub fn store(&self, dir: &Path) -> Result<()> {
        let json = serde_json::to_vec_pretty(self).map_err(|_| Error::CorruptHeader)?;
        let tmp = dir.join(format!("{HEADER_FILE}.neu"));
        {
            let mut f = crate::fsutil::create_private_file(&tmp)?;
            f.write_all(&json)?;
            f.sync_all()?;
        }
        fs::rename(&tmp, dir.join(HEADER_FILE))?;
        Ok(())
    }
}

pub(crate) fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0f) as usize] as char);
    }
    s
}

pub(crate) fn hex_decode(s: &str) -> Result<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return Err(Error::CorruptHeader);
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).map_err(|_| Error::CorruptHeader))
        .collect()
}

pub(crate) fn hex_array<const N: usize>(s: &str) -> Result<[u8; N]> {
    hex_decode(s)?.try_into().map_err(|_| Error::CorruptHeader)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_roundtrip() {
        let data = [0u8, 1, 0x7f, 0x80, 0xff];
        assert_eq!(hex_decode(&hex_encode(&data)).unwrap(), data);
        assert!(hex_decode("abc").is_err());
        assert!(hex_decode("zz").is_err());
    }
}
