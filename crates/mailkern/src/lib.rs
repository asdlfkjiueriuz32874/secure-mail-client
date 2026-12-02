//! Mail-Kern des Secure Mailclient: Konten, Zugangsdaten und
//! Serververbindungen mit striktem TLS.

#![forbid(unsafe_code)]

pub mod account;
pub mod credentials;
mod error;
pub mod imap;
pub mod smtp;
pub mod tls;

pub use error::{Error, Result};
