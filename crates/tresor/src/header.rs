//! Kopfdatei des Tresors (`tresor.json`).
//!
//! Enthält nur öffentliche Parameter und den verpackten Datenschlüssel,
//! keine Nutzerdaten und nichts, was ohne Passwort verwertbar wäre.
//!
//! Fassung 2 (#176): Die Generation des Datenschlüssels (zählt jede
//! Erneuerung) und die Kennungen aller Faktoren gehören zu den
//! authentifizierten Daten des Passwort-Fachs; jeder neu verpackte Faktor
//! bindet die Generation ebenfalls. Fassung 1 bleibt lesbar, neu geschrieben
//! wird immer Fassung 2. Die Datenbank führt dieselbe Generation; eine
//! Kopfdatei mit kleinerer Generation wird abgelehnt.

use std::fs;
use std::io::Write;
use std::path::Path;

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::error::{Error, Result};
use crate::kdf::{self, KEY_LEN, KdfParams, NONCE_LEN, SALT_LEN};

pub const HEADER_FILE: &str = "tresor.json";
const FORMAT: &str = "secure-mail-client/tresor";
const VERSION: u32 = 2;
const LEGACY_VERSION: u32 = 1;
/// Nächste Kopfdatei während einer Schlüsselerneuerung (#176).
pub const ROTATION_FILE: &str = "tresor.json.rotation";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Header {
    pub format: String,
    pub version: u32,
    /// Generation des Datenschlüssels (#176); Fassung 1: immer 0.
    #[serde(default)]
    pub generation: u64,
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
        Self::seal_with(password, dek, params, 0, Vec::new())
    }

    /// Wie [`Header::seal`] mit Generation und Faktoren (Fassung 2; die
    /// Faktor-Kennungen gehen in die authentifizierten Daten ein).
    pub fn seal_with(
        password: &[u8],
        dek: &[u8; KEY_LEN],
        params: KdfParams,
        generation: u64,
        factors: Vec<crate::factor::Factor>,
    ) -> Result<Header> {
        let mut header = Header {
            format: FORMAT.to_owned(),
            version: VERSION,
            generation,
            kdf: params,
            salt: String::new(),
            nonce: String::new(),
            wrapped_key: String::new(),
            factors,
        };
        header.rewrap(password, dek)?;
        Ok(header)
    }

    /// Verpackt `dek` neu für `password` (neues Salt und Nonce) mit den
    /// aktuellen Feldern als authentifizierte Daten; schreibt Fassung 2.
    /// Nötig, wenn sich die Faktorliste ändert.
    pub fn rewrap(&mut self, password: &[u8], dek: &[u8; KEY_LEN]) -> Result<()> {
        let salt = kdf::random_bytes::<SALT_LEN>()?;
        let nonce = kdf::random_bytes::<NONCE_LEN>()?;
        self.version = VERSION;
        self.salt = hex_encode(salt.as_ref());
        self.nonce = hex_encode(nonce.as_ref());
        let kek = kdf::derive_kek(password, &salt, &self.kdf)?;
        let wrapped = kdf::wrap_key(&kek, dek, &nonce, &self.aad())?;
        self.wrapped_key = hex_encode(&wrapped);
        Ok(())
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
        if self.format != FORMAT || (self.version != VERSION && self.version != LEGACY_VERSION) {
            return Err(Error::CorruptHeader);
        }
        if self.version == LEGACY_VERSION && self.generation != 0 {
            return Err(Error::CorruptHeader);
        }
        if self.factors.len() > crate::factor::MAX_FACTORS {
            return Err(Error::CorruptHeader);
        }
        let mut ids: Vec<&str> = Vec::new();
        for f in &self.factors {
            f.validate()?;
            // Ein neu verpackter Faktor gehört zur Generation der Kopfdatei.
            if f.generation.is_some_and(|g| g != self.generation) {
                return Err(Error::CorruptHeader);
            }
            if ids.contains(&f.id.as_str()) {
                return Err(Error::CorruptHeader);
            }
            ids.push(&f.id);
        }
        self.kdf.validate()
    }

    /// Zusätzliche authentifizierte Daten: alle Felder außer dem Schlüssel;
    /// ab Fassung 2 auch Generation und die sortierten Faktor-Kennungen.
    fn aad(&self) -> Vec<u8> {
        let mut aad = format!(
            "{}|{}|{}|{}|{}|{}|{}",
            self.format,
            self.version,
            self.kdf.memory_kib,
            self.kdf.iterations,
            self.kdf.parallelism,
            self.salt,
            self.nonce
        );
        if self.version != LEGACY_VERSION {
            let mut ids: Vec<&str> = self.factors.iter().map(|f| f.id.as_str()).collect();
            ids.sort_unstable();
            aad.push_str(&format!("|g{}|f{}", self.generation, ids.join(",")));
        }
        aad.into_bytes()
    }

    pub fn load(dir: &Path) -> Result<Header> {
        Self::load_file(&dir.join(HEADER_FILE))
    }

    /// Kopfdatei einer unterbrochenen Schlüsselerneuerung, falls vorhanden.
    pub fn load_rotation(dir: &Path) -> Result<Option<Header>> {
        match Self::load_file(&dir.join(ROTATION_FILE)) {
            Ok(h) => Ok(Some(h)),
            Err(Error::NotFound) => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn load_file(path: &Path) -> Result<Header> {
        let data = match fs::read(path) {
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
        self.store_as(dir, HEADER_FILE)
    }

    /// Wie [`Header::store`] unter anderem Namen (z. B. [`ROTATION_FILE`]).
    pub fn store_as(&self, dir: &Path, name: &str) -> Result<()> {
        let json = serde_json::to_vec_pretty(self).map_err(|_| Error::CorruptHeader)?;
        let tmp = dir.join(format!("{HEADER_FILE}.neu"));
        {
            let mut f = crate::fsutil::create_private_file(&tmp)?;
            f.write_all(&json)?;
            f.sync_all()?;
        }
        fs::rename(&tmp, dir.join(name))?;
        sync_dir(dir);
        Ok(())
    }

    /// Macht die erneuerte Kopfdatei zur gültigen (atomar umbenennen).
    pub fn commit_rotation(dir: &Path) -> Result<()> {
        fs::rename(dir.join(ROTATION_FILE), dir.join(HEADER_FILE))?;
        sync_dir(dir);
        Ok(())
    }

    /// Verwirft eine nicht angewendete Schlüsselerneuerung.
    pub fn discard_rotation(dir: &Path) -> Result<()> {
        match fs::remove_file(dir.join(ROTATION_FILE)) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
}

/// Umbenennungen dauerhaft machen (Unix: Ordner synchronisieren).
fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    if let Ok(d) = fs::File::open(dir) {
        let _ = d.sync_all();
    }
    #[cfg(not(unix))]
    let _ = dir;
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
