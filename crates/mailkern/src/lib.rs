//! Mail-Kern des Secure Mailclient: Konten, Zugangsdaten und
//! Serververbindungen mit striktem TLS.

#![forbid(unsafe_code)]

pub mod account;
pub mod actions;
pub mod aliases;
pub mod autoconfig;
pub mod backup;
pub mod credentials;
pub mod dav;
pub mod decrypted;
pub mod drafts;
mod error;
pub mod export;
pub mod favorites;
pub mod folders;
pub mod html;
pub mod html_view;
pub mod imap;
pub mod labels;
pub mod mailto;
pub mod mime;
pub mod openpgp;
pub mod reactions;
pub mod relay;
pub mod remove;
pub mod rules;
pub mod search;
pub mod send;
pub mod server_drafts;
pub mod smtp;
pub mod store;
pub mod sync;
pub mod tls;
pub mod update;
pub mod viewer;
pub mod watch;

pub use error::{Error, Result};
