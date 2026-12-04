//! OpenPGP (RFC 9580) mit Sequoia-PGP: Schlüssel bewerten, ablegen, nutzen;
//! PGP/MIME lesen und senden.

pub mod autocrypt;
pub mod keys;
pub mod keystore;
pub mod message;
pub mod online;
pub mod outgoing;
pub mod pgpmime;
