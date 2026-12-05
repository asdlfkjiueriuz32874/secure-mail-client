//! Nachgestellte Mailserver für automatisierte Tests.
//!
//! Erzeugt bei jedem Lauf eine eigene Test-CA und Serverzertifikate
//! (keine Schlüssel im Repository). Die Server verhalten sich nur so weit
//! wie ein echter Server, wie die Tests es brauchen, und können gezielt
//! Fehlverhalten zeigen (fehlendes STARTTLS, eingeschleuste Daten usw.).
//! Nur synthetische Konten und Daten.

pub mod http;
pub mod imap;
pub mod relay;
pub mod smtp;

use std::sync::Arc;

use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, Issuer, KeyPair};
use rustls::ServerConfig;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

/// Hostname, unter dem die Testserver erreichbar sind.
pub const HOST: &str = "localhost";

/// Eine nur für einen Testlauf erzeugte Zertifizierungsstelle.
pub struct TestCa {
    cert: CertificateDer<'static>,
    cert_pem: String,
    issuer: Issuer<'static, KeyPair>,
}

impl TestCa {
    pub fn new(name: &str) -> TestCa {
        let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params.distinguished_name.push(DnType::CommonName, name);
        let key = KeyPair::generate().unwrap();
        let ca = params.self_signed(&key).unwrap();
        TestCa {
            cert: ca.der().clone(),
            cert_pem: ca.pem(),
            issuer: Issuer::new(params, key),
        }
    }

    /// Wurzelzertifikat, dem der Client im Test vertraut.
    pub fn root(&self) -> CertificateDer<'static> {
        self.cert.clone()
    }

    /// TLS-Konfiguration für einen Server mit den angegebenen Namen.
    pub fn server_config(&self, names: &[&str]) -> Arc<ServerConfig> {
        self.server_config_with_cert(names).0
    }

    /// Serverzertifikat (mit Kette) und Schlüssel als PEM, z. B. für einen
    /// externen Prozess im Test. Nur für Testläufe erzeugt.
    pub fn server_pem(&self, names: &[&str]) -> (String, String) {
        let params =
            CertificateParams::new(names.iter().map(|n| n.to_string()).collect::<Vec<_>>())
                .unwrap();
        let key = KeyPair::generate().unwrap();
        let cert = params.signed_by(&key, &self.issuer).unwrap();
        let chain = format!("{}{}", cert.pem(), self.cert_pem);
        (chain, key.serialize_pem())
    }

    /// Wie [`TestCa::server_config`], zusätzlich mit dem Serverzertifikat
    /// (z. B. für Pin-Tests).
    pub fn server_config_with_cert(
        &self,
        names: &[&str],
    ) -> (Arc<ServerConfig>, CertificateDer<'static>) {
        let params =
            CertificateParams::new(names.iter().map(|n| n.to_string()).collect::<Vec<_>>())
                .unwrap();
        let key = KeyPair::generate().unwrap();
        let cert = params.signed_by(&key, &self.issuer).unwrap().der().clone();
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der()));
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = Arc::new(
            ServerConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(vec![cert.clone(), self.cert.clone()], key)
                .unwrap(),
        );
        (config, cert)
    }
}

/// Erzeugt ein zufälliges Test-Passwort (keine festen Geheimnisse im Code).
pub fn random_secret() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    // Ausreichend für Tests; kein kryptografischer Zweck.
    let mut x = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos() as u64
        ^ (std::process::id() as u64).rotate_left(32);
    let mut out = String::with_capacity(24);
    for _ in 0..24 {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        out.push(char::from(b'a' + (x % 26) as u8));
    }
    out
}
