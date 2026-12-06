//! Verschlüsselter lokaler Speicher des Secure Mailclient.
//!
//! - Zufälliger 256-Bit-Datenschlüssel, verpackt mit Argon2id
//!   (64 MiB, t=3, p=4, 128-Bit-Salt) und XChaCha20-Poly1305.
//! - Optional zusätzlich mit Hardware-Token-Faktoren verpackt (HKDF-SHA256,
//!   siehe [`factor`]); das Master-Passwort bleibt immer gültig.
//! - Daten in SQLCipher (AES-256).
//! - Sperre manuell, nach Inaktivität und bei Systemsperre.

#![forbid(unsafe_code)]

pub mod autolock;
pub mod backup;
mod error;
pub mod factor;
mod fsutil;
pub mod header;
pub mod kdf;
mod vault;

pub use autolock::AutoLock;
pub use error::{Error, Result};
pub use fsutil::exclude_from_search;
pub use kdf::KdfParams;
pub use vault::{DB_FILE, MIN_PASSWORD_CHARS, OpGuard, Vault};
