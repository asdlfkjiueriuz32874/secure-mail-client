//! Zugangsdaten je Konto und Serverziel.
//!
//! Gespeichert wird nur im Schlüsselbund des Systems. Ist keiner verfügbar,
//! bleibt das Passwort ausschließlich im Arbeitsspeicher und wird bei der
//! Sperre gelöscht (Konzept Kap. 2: ohne Schlüsselbund kein Speichern).
//!
//! Der Schlüssel enthält Konto, Dienst, Server, Port und Benutzername. Ändert
//! sich das Serverziel, passt der alte Eintrag nicht mehr: Zugangsdaten
//! gelangen nie an einen anderen Server.

use std::collections::HashMap;
use std::sync::Mutex;

use zeroize::Zeroizing;

use crate::account::{Account, Server};
use crate::error::{Error, Result};

const SERVICE: &str = "secure-mail-client";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Service {
    Imap,
    Smtp,
}

/// Eindeutiger Schlüssel für ein Passwort.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CredentialKey(String);

impl CredentialKey {
    pub fn new(account: &Account, service: Service) -> CredentialKey {
        match service {
            Service::Imap => Self::imap(&account.id, &account.imap, &account.username),
            Service::Smtp => CredentialKey(format!(
                "{}/smtp/{}:{}/{}",
                account.id, account.smtp.host, account.smtp.port, account.username
            )),
        }
    }

    /// IMAP-Zugang ohne vollständiges Konto (z. B. Überwachung im
    /// gesperrten Zustand); gleicher Schlüssel wie [`CredentialKey::new`].
    pub fn imap(account_id: &str, server: &Server, username: &str) -> CredentialKey {
        CredentialKey(format!(
            "{account_id}/imap/{}:{}/{username}",
            server.host, server.port
        ))
    }

    /// Zugangsdaten eines DAV-Kontos, gebunden an Origin und Benutzer.
    pub fn dav(account_id: &str, base: &url::Url, username: &str) -> CredentialKey {
        CredentialKey(format!(
            "{account_id}/dav/{}/{username}",
            crate::dav::client::origin(base)
        ))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Überträgt die Zugangsdaten nach einer Kontoänderung. Mit `password`
/// werden sie für die neuen Ziele gespeichert und alte Einträge entfernt.
/// Ohne Passwort sind nur Änderungen erlaubt, die die Ziele nicht ändern:
/// Ein gespeichertes Passwort geht nie an einen anderen Server oder
/// Benutzernamen.
pub fn rebind(
    store: &dyn CredentialStore,
    old: &Account,
    new: &Account,
    password: Option<&str>,
) -> Result<()> {
    for svc in [Service::Imap, Service::Smtp] {
        let (ok, nk) = (CredentialKey::new(old, svc), CredentialKey::new(new, svc));
        match password {
            Some(pw) => {
                store.store(&nk, pw)?;
                if ok != nk {
                    store.remove(&ok)?;
                }
            }
            None if ok != nk => return Err(Error::MissingCredentials),
            None => {}
        }
    }
    Ok(())
}

pub trait CredentialStore: Send + Sync {
    fn store(&self, key: &CredentialKey, secret: &str) -> Result<()>;
    fn load(&self, key: &CredentialKey) -> Result<Option<Zeroizing<String>>>;
    fn remove(&self, key: &CredentialKey) -> Result<()>;
    /// Bleibt das Passwort über eine Sperre hinaus erhalten?
    fn persistent(&self) -> bool;
}

/// Schlüsselbund des Systems (macOS Keychain, Windows Credential Manager,
/// Linux Secret Service).
pub struct SystemKeyring;

impl SystemKeyring {
    fn entry(key: &CredentialKey) -> Result<keyring::Entry> {
        keyring::Entry::new(SERVICE, key.as_str()).map_err(|_| Error::Keyring)
    }

    /// Prüft, ob ein Schlüsselbund nutzbar ist (Schreiben, Lesen, Löschen
    /// eines Probeeintrags ohne Geheimnis).
    pub fn available() -> bool {
        let Ok(e) = keyring::Entry::new(SERVICE, "verfuegbarkeitstest") else {
            return false;
        };
        let ok = e.set_password("-").is_ok() && e.get_password().is_ok();
        let _ = e.delete_credential();
        ok
    }
}

impl CredentialStore for SystemKeyring {
    fn store(&self, key: &CredentialKey, secret: &str) -> Result<()> {
        Self::entry(key)?
            .set_password(secret)
            .map_err(|_| Error::Keyring)
    }

    fn load(&self, key: &CredentialKey) -> Result<Option<Zeroizing<String>>> {
        match Self::entry(key)?.get_password() {
            Ok(p) => Ok(Some(Zeroizing::new(p))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(_) => Err(Error::Keyring),
        }
    }

    fn remove(&self, key: &CredentialKey) -> Result<()> {
        match Self::entry(key)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(_) => Err(Error::Keyring),
        }
    }

    fn persistent(&self) -> bool {
        true
    }
}

/// Nur im Arbeitsspeicher; wird bei der Sperre geleert.
#[derive(Default)]
pub struct SessionStore {
    map: Mutex<HashMap<CredentialKey, Zeroizing<String>>>,
}

impl SessionStore {
    pub fn clear(&self) {
        self.lock().clear();
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<CredentialKey, Zeroizing<String>>> {
        self.map.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl CredentialStore for SessionStore {
    fn store(&self, key: &CredentialKey, secret: &str) -> Result<()> {
        self.lock()
            .insert(key.clone(), Zeroizing::new(secret.to_owned()));
        Ok(())
    }

    fn load(&self, key: &CredentialKey) -> Result<Option<Zeroizing<String>>> {
        Ok(self.lock().get(key).cloned())
    }

    fn remove(&self, key: &CredentialKey) -> Result<()> {
        self.lock().remove(key);
        Ok(())
    }

    fn persistent(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::Security;

    fn konto(host: &str) -> Account {
        let s = |h: &str, p| Server {
            host: h.into(),
            port: p,
            security: Security::Tls,
        };
        Account {
            id: "0123".into(),
            name: "T".into(),
            email: "a@example.org".into(),
            username: "a".into(),
            imap: s(host, 993),
            smtp: s("smtp.example.org", 465),
        }
    }

    #[test]
    fn schluessel_haengt_am_serverziel() {
        let a = konto("imap.example.org");
        let b = konto("imap.anderer.example.org");
        assert_ne!(
            CredentialKey::new(&a, Service::Imap),
            CredentialKey::new(&b, Service::Imap)
        );
        assert_ne!(
            CredentialKey::new(&a, Service::Imap),
            CredentialKey::new(&a, Service::Smtp)
        );
    }

    #[test]
    fn passwort_gilt_nicht_fuer_geaendertes_serverziel() {
        let store = SessionStore::default();
        let a = konto("imap.example.org");
        store
            .store(&CredentialKey::new(&a, Service::Imap), "geheim-test")
            .unwrap();
        let umgezogen = konto("imap.boese.example.org");
        assert!(
            store
                .load(&CredentialKey::new(&umgezogen, Service::Imap))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn sitzungsspeicher_wird_geleert() {
        let store = SessionStore::default();
        let k = CredentialKey::new(&konto("imap.example.org"), Service::Imap);
        store.store(&k, "geheim-test").unwrap();
        assert!(store.load(&k).unwrap().is_some());
        store.clear();
        assert!(store.load(&k).unwrap().is_none());
        assert!(!store.persistent());
    }
}
