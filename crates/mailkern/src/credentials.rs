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

    /// Token für den Relay, gebunden an seine Adresse: Ein Token geht nie
    /// an einen anderen Relay.
    pub fn relay(url: &url::Url) -> CredentialKey {
        CredentialKey(format!("relay/{}", url.as_str()))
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

/// Zwischenspeicher vor einem dauerhaften Speicher (Schlüsselbund): Jedes
/// Passwort wird nach dem Entsperren höchstens einmal aus dem Schlüsselbund
/// gelesen (macOS fragt sonst bei jedem Zugriff) und bis zur Sperre im
/// Arbeitsspeicher gehalten. Gesperrt wird nichts zwischengespeichert;
/// [`CachedStore::lock`] löscht alles (Zeroizing).
///
/// Zusätzlich hält er Passwörter, die der Nutzer nur für diese Sitzung
/// eingibt (Schlüsselbund verweigert), ohne sie dauerhaft abzulegen.
pub struct CachedStore {
    inner: std::sync::Arc<dyn CredentialStore>,
    cache: Mutex<HashMap<CredentialKey, Zeroizing<String>>>,
    active: std::sync::atomic::AtomicBool,
}

impl CachedStore {
    pub fn new(inner: std::sync::Arc<dyn CredentialStore>) -> CachedStore {
        CachedStore {
            inner,
            cache: Mutex::default(),
            active: std::sync::atomic::AtomicBool::new(false),
        }
    }

    fn map(&self) -> std::sync::MutexGuard<'_, HashMap<CredentialKey, Zeroizing<String>>> {
        self.cache.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Nach dem Entsperren: Zwischenspeicher erlaubt.
    pub fn unlock(&self) {
        self.active.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// Bei der Sperre: alles löschen, nichts mehr zwischenspeichern.
    pub fn lock(&self) {
        self.active
            .store(false, std::sync::atomic::Ordering::SeqCst);
        self.map().clear();
    }

    /// Passwort nur für diese Sitzung (bis zur Sperre), nicht im Schlüsselbund.
    pub fn remember_for_session(&self, key: &CredentialKey, secret: &str) -> Result<()> {
        if !self.active.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(Error::Cancelled);
        }
        self.map()
            .insert(key.clone(), Zeroizing::new(secret.to_owned()));
        Ok(())
    }

    /// Liegt ein Passwort im Zwischenspeicher? (Ohne Schlüsselbund-Zugriff.)
    pub fn cached(&self, key: &CredentialKey) -> bool {
        self.map().contains_key(key)
    }
}

impl CredentialStore for CachedStore {
    fn store(&self, key: &CredentialKey, secret: &str) -> Result<()> {
        self.inner.store(key, secret)?;
        if self.active.load(std::sync::atomic::Ordering::SeqCst) {
            self.map()
                .insert(key.clone(), Zeroizing::new(secret.to_owned()));
        }
        Ok(())
    }

    fn load(&self, key: &CredentialKey) -> Result<Option<Zeroizing<String>>> {
        if let Some(p) = self.map().get(key) {
            return Ok(Some(p.clone()));
        }
        let p = self.inner.load(key)?;
        if let Some(p) = &p
            && self.active.load(std::sync::atomic::Ordering::SeqCst)
        {
            self.map().insert(key.clone(), p.clone());
        }
        Ok(p)
    }

    fn remove(&self, key: &CredentialKey) -> Result<()> {
        self.map().remove(key);
        self.inner.remove(key)
    }

    fn persistent(&self) -> bool {
        self.inner.persistent()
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

    /// Schlüsselbund-Attrappe: zählt Lesezugriffe, kann Zugriff verweigern.
    #[derive(Default)]
    struct Zaehler {
        inner: SessionStore,
        loads: std::sync::atomic::AtomicUsize,
        verweigert: std::sync::atomic::AtomicBool,
    }

    impl CredentialStore for Zaehler {
        fn store(&self, k: &CredentialKey, s: &str) -> Result<()> {
            self.inner.store(k, s)
        }
        fn load(&self, k: &CredentialKey) -> Result<Option<Zeroizing<String>>> {
            self.loads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if self.verweigert.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(Error::Keyring);
            }
            self.inner.load(k)
        }
        fn remove(&self, k: &CredentialKey) -> Result<()> {
            self.inner.remove(k)
        }
        fn persistent(&self) -> bool {
            true
        }
    }

    fn zugriffe(z: &Zaehler) -> usize {
        z.loads.load(std::sync::atomic::Ordering::SeqCst)
    }

    #[test]
    fn zwischenspeicher_liest_schluesselbund_einmal_je_entsperren() {
        let z = std::sync::Arc::new(Zaehler::default());
        let c = CachedStore::new(z.clone());
        let k = CredentialKey::new(&konto("imap.example.org"), Service::Smtp);
        let geheim = crate::account::new_id();
        z.inner.store(&k, &geheim).unwrap();
        // Gesperrt: kein Zwischenspeichern.
        c.load(&k).unwrap();
        c.load(&k).unwrap();
        assert_eq!(zugriffe(&z), 2);
        c.unlock();
        for _ in 0..5 {
            assert_eq!(c.load(&k).unwrap().unwrap().as_str(), geheim);
        }
        assert_eq!(zugriffe(&z), 3);
        assert!(c.cached(&k));
        // Sperre löscht den Zwischenspeicher.
        c.lock();
        assert!(!c.cached(&k));
        c.load(&k).unwrap();
        assert_eq!(zugriffe(&z), 4);
        assert!(!c.cached(&k));
    }

    #[test]
    fn verweigerter_schluesselbund_und_sitzungspasswort() {
        let z = std::sync::Arc::new(Zaehler::default());
        z.verweigert
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let c = CachedStore::new(z.clone());
        let k = CredentialKey::new(&konto("imap.example.org"), Service::Imap);
        let geheim = crate::account::new_id();
        // Gesperrt keine Sitzungspasswörter.
        assert!(c.remember_for_session(&k, &geheim).is_err());
        c.unlock();
        assert!(matches!(c.load(&k), Err(Error::Keyring)));
        // Eingabe von Hand gilt bis zur Sperre, ohne Schlüsselbund.
        c.remember_for_session(&k, &geheim).unwrap();
        assert_eq!(c.load(&k).unwrap().unwrap().as_str(), geheim);
        assert!(z.inner.load(&k).unwrap().is_none());
        c.lock();
        assert!(matches!(c.load(&k), Err(Error::Keyring)));
    }

    #[test]
    fn entfernen_loescht_auch_zwischenspeicher() {
        let z = std::sync::Arc::new(Zaehler::default());
        let c = CachedStore::new(z.clone());
        c.unlock();
        let k = CredentialKey::new(&konto("imap.example.org"), Service::Imap);
        c.store(&k, &crate::account::new_id()).unwrap();
        assert!(c.cached(&k));
        c.remove(&k).unwrap();
        assert!(!c.cached(&k));
        assert!(c.load(&k).unwrap().is_none());
    }
}
