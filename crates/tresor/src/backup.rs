//! Getrennt verschlüsselte Sicherung (Konzept Abschn. 7 „Wiederherstellung“).
//!
//! Die Sicherung wird nicht mit dem Master-Passwort, sondern mit einem
//! eigenen, zufälligen Wiederherstellungsgeheimnis geschützt, das der Nutzer
//! getrennt aufbewahrt. So hilft sie auch, wenn das Master-Passwort
//! vergessen und der Tresor zurückgesetzt wurde.
//!
//! Format: `SMCSICH1` | Argon2id-Parameter (3 × u32 LE) | Salt (16) |
//! Nonce (24) | XChaCha20-Poly1305(Inhalt). Kopf als AAD gebunden;
//! Parameter werden vor der Ableitung begrenzt (`KdfParams::validate`).

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use zeroize::Zeroizing;

use crate::kdf::{self, KdfParams, NONCE_LEN, SALT_LEN};
use crate::{Error, Result};

const MAGIC: &[u8; 8] = b"SMCSICH1";
const HEAD_LEN: usize = 8 + 12 + SALT_LEN + NONCE_LEN;
/// Höchstgröße einer Sicherung.
pub const MAX_BACKUP: usize = 256 * 1024 * 1024;
/// Länge des Wiederherstellungsgeheimnisses in Bytes (160 Bit).
pub const SECRET_LEN: usize = 20;

const ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

/// Neues Wiederherstellungsgeheimnis, lesbar in Gruppen zu vier Zeichen
/// (Base32 ohne leicht verwechselbare Zeichen I, O, 0, 1).
pub fn new_secret() -> Result<Zeroizing<String>> {
    let raw = kdf::random_bytes::<SECRET_LEN>()?;
    let mut bits: u64 = 0;
    let mut n = 0;
    let mut out = Zeroizing::new(String::new());
    for b in raw.iter() {
        bits = (bits << 8) | u64::from(*b);
        n += 8;
        while n >= 5 {
            n -= 5;
            out.push(ALPHABET[((bits >> n) & 31) as usize] as char);
        }
    }
    let grouped: String = out
        .as_bytes()
        .chunks(4)
        .map(|c| std::str::from_utf8(c).unwrap_or(""))
        .collect::<Vec<_>>()
        .join("-");
    Ok(Zeroizing::new(grouped))
}

/// Normalform eines eingegebenen Geheimnisses (Groß, ohne Trenner).
pub fn normalize_secret(s: &str) -> Result<Zeroizing<String>> {
    let n: String = s
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .map(|c| c.to_ascii_uppercase())
        .collect();
    if n.len() != 32 || !n.bytes().all(|b| ALPHABET.contains(&b)) {
        return Err(Error::InvalidValue(
            "Wiederherstellungsgeheimnis ist ungültig",
        ));
    }
    Ok(Zeroizing::new(n))
}

/// Verschlüsselt den Inhalt einer Sicherung.
pub fn seal(secret: &str, plain: &[u8]) -> Result<Vec<u8>> {
    let secret = normalize_secret(secret)?;
    if plain.len() > MAX_BACKUP {
        return Err(Error::InvalidValue("Sicherung ist zu groß"));
    }
    let params = KdfParams::RECOMMENDED;
    let salt = kdf::random_bytes::<SALT_LEN>()?;
    let nonce = kdf::random_bytes::<NONCE_LEN>()?;
    let mut head = Vec::with_capacity(HEAD_LEN);
    head.extend_from_slice(MAGIC);
    head.extend_from_slice(&params.memory_kib.to_le_bytes());
    head.extend_from_slice(&params.iterations.to_le_bytes());
    head.extend_from_slice(&params.parallelism.to_le_bytes());
    head.extend_from_slice(salt.as_ref());
    head.extend_from_slice(nonce.as_ref());
    let key = kdf::derive_kek(secret.as_bytes(), &salt, &params)?;
    let cipher = XChaCha20Poly1305::new(key.as_ref().into());
    let ct = cipher
        .encrypt(
            XNonce::from_slice(nonce.as_ref()),
            Payload {
                msg: plain,
                aad: &head,
            },
        )
        .map_err(|_| Error::Kdf)?;
    let mut out = head;
    out.extend_from_slice(&ct);
    Ok(out)
}

/// Entschlüsselt eine Sicherung. Falsches Geheimnis oder veränderte Datei:
/// [`Error::WrongPassword`]; unbekanntes Format: [`Error::CorruptHeader`].
pub fn open(secret: &str, data: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    let secret = normalize_secret(secret)?;
    if data.len() < HEAD_LEN + 16 || data.len() > MAX_BACKUP + HEAD_LEN + 16 {
        return Err(Error::CorruptHeader);
    }
    let (head, ct) = data.split_at(HEAD_LEN);
    if &head[..8] != MAGIC {
        return Err(Error::CorruptHeader);
    }
    let u = |i: usize| u32::from_le_bytes([head[i], head[i + 1], head[i + 2], head[i + 3]]);
    let params = KdfParams {
        memory_kib: u(8),
        iterations: u(12),
        parallelism: u(16),
    };
    params.validate()?;
    // Salt aus dem Kopf der Datei (beim Sichern zufällig erzeugt).
    let salt: [u8; SALT_LEN] = head[20..20 + SALT_LEN]
        .try_into()
        .map_err(|_| Error::CorruptHeader)?;
    let nonce = &head[20 + SALT_LEN..HEAD_LEN];
    let key = kdf::derive_kek(secret.as_bytes(), &salt, &params)?;
    let cipher = XChaCha20Poly1305::new(key.as_ref().into());
    cipher
        .decrypt(XNonce::from_slice(nonce), Payload { msg: ct, aad: head })
        .map(Zeroizing::new)
        .map_err(|_| Error::WrongPassword)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rundlauf_und_manipulation() {
        let s = new_secret().unwrap();
        assert_eq!(s.len(), 39, "8 Gruppen zu 4 mit Trennern");
        let data = seal(&s, b"Inhalt der Sicherung").unwrap();
        assert!(!data.windows(7).any(|w| w == b"Inhalt "), "kein Klartext");
        // Eingabe klein und mit Leerzeichen funktioniert.
        let lower = s.to_lowercase().replace('-', " ");
        assert_eq!(&open(&lower, &data).unwrap()[..], b"Inhalt der Sicherung");
        // Falsches Geheimnis, veränderter Inhalt oder Kopf: abgelehnt.
        let other = new_secret().unwrap();
        assert!(matches!(open(&other, &data), Err(Error::WrongPassword)));
        let mut bad = data.clone();
        let last = bad.len() - 1;
        bad[last] ^= 1;
        assert!(matches!(open(&s, &bad), Err(Error::WrongPassword)));
        let mut bad = data.clone();
        bad[30] ^= 1; // Salt
        assert!(open(&s, &bad).is_err());
        let mut bad = data.clone();
        bad[8] = 0xff; // Parameter außerhalb der Grenzen
        bad[9] = 0xff;
        bad[10] = 0xff;
        bad[11] = 0x7f;
        assert!(open(&s, &bad).is_err());
        assert!(matches!(open(&s, b"kurz"), Err(Error::CorruptHeader)));
        assert!(normalize_secret("ABC").is_err());
        assert!(
            normalize_secret(&"I".repeat(32)).is_err(),
            "I nicht im Alphabet"
        );
    }
}
