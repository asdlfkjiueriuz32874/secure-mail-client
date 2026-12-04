//! TLS-Profil für alle Serververbindungen (siehe `docs/tls-profil.md`).
//!
//! - rustls mit dem Kryptoanbieter `ring`.
//! - TLS 1.3 bevorzugt, TLS 1.2 nur mit den rustls-Standardsuiten
//!   (ECDHE, AEAD, Extended Master Secret). Ältere Versionen gibt es nicht.
//! - Zertifikatsprüfung inkl. Dienstname immer aktiv. Es gibt keine Option,
//!   sie abzuschalten.

use std::sync::Arc;

use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, RootCertStore};
use rustls_platform_verifier::BuilderVerifierExt;

use crate::error::{Error, Result};

/// Vertrauensanker für Serverzertifikate.
#[derive(Clone, Debug)]
pub enum Trust {
    /// Zertifikatsspeicher und Prüfung des Betriebssystems (Standard).
    Platform,
    /// Nur die angegebenen Wurzelzertifikate, z. B. eine Test-CA. Die
    /// Prüfung selbst ist dieselbe; nur die Vertrauensanker sind andere.
    Roots(Vec<CertificateDer<'static>>),
}

fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

pub fn client_config(trust: &Trust) -> Result<Arc<ClientConfig>> {
    let builder = ClientConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
        .map_err(|_| Error::Tls)?;
    let mut config = match trust {
        Trust::Platform => builder
            .with_platform_verifier()
            .map_err(|_| Error::Tls)?
            .with_no_client_auth(),
        Trust::Roots(certs) => {
            let mut roots = RootCertStore::empty();
            for c in certs {
                roots.add(c.clone()).map_err(|_| Error::Tls)?;
            }
            builder.with_root_certificates(roots).with_no_client_auth()
        }
    };
    // Keine Wiederaufnahme früherer Sitzungen über Kontogrenzen hinweg.
    config.resumption = rustls::client::Resumption::disabled();
    Ok(Arc::new(config))
}

pub fn server_name(host: &str) -> Result<ServerName<'static>> {
    ServerName::try_from(host.to_owned())
        .map_err(|_| Error::InvalidInput("Servername ist ungültig"))
}

/// Ordnet einen Fehler aus dem TLS-Handshake ein.
pub(crate) fn classify(e: &std::io::Error) -> Error {
    if let Some(inner) = e.get_ref()
        && let Some(tls) = inner.downcast_ref::<rustls::Error>()
    {
        return match tls {
            rustls::Error::InvalidCertificate(_) | rustls::Error::NoCertificatesPresented => {
                Error::Certificate
            }
            _ => Error::Tls,
        };
    }
    Error::Tls
}

/// TLS-Parameter für lettre (SMTP) mit demselben Profil.
pub(crate) fn smtp_parameters(
    host: &str,
    trust: &Trust,
) -> Result<lettre::transport::smtp::client::TlsParameters> {
    use lettre::transport::smtp::client::{
        Certificate, CertificateStore, TlsParameters, TlsVersion,
    };
    let mut b = TlsParameters::builder(host.to_owned()).set_min_tls_version(TlsVersion::Tlsv12);
    if let Trust::Roots(certs) = trust {
        b = b.certificate_store(CertificateStore::None);
        for c in certs {
            b = b.add_root_certificate(Certificate::from_der(c.to_vec()).map_err(|_| Error::Tls)?);
        }
    }
    b.build_rustls().map_err(|_| Error::Tls)
}

// ------------------------------------------------------------------ Relay

/// SHA-256 des öffentlichen Schlüssels (SubjectPublicKeyInfo) eines
/// Zertifikats, wie für den optionalen Relay-Pin verwendet.
pub fn spki_sha256(cert: &CertificateDer<'_>) -> Option<[u8; 32]> {
    use sha2::{Digest, Sha256};
    let (_, parsed) = x509_parser::parse_x509_certificate(cert.as_ref()).ok()?;
    Some(Sha256::digest(parsed.tbs_certificate.subject_pki.raw).into())
}

/// Prüft zuerst normal (Kette, Gültigkeit, Dienstname) und verlangt danach
/// zusätzlich, dass der Schlüssel des Serverzertifikats dem Pin entspricht.
/// Der Pin ersetzt die normale Prüfung nie.
#[derive(Debug)]
struct PinnedVerifier {
    inner: Arc<dyn rustls::client::danger::ServerCertVerifier>,
    pin: [u8; 32],
}

impl rustls::client::danger::ServerCertVerifier for PinnedVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp: &[u8],
        now: rustls::pki_types::UnixTime,
    ) -> std::result::Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        let ok =
            self.inner
                .verify_server_cert(end_entity, intermediates, server_name, ocsp, now)?;
        match spki_sha256(end_entity) {
            Some(h) if h == self.pin => Ok(ok),
            _ => Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::ApplicationVerificationFailure,
            )),
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.inner.supported_verify_schemes()
    }
}

/// TLS für die Verbindung zum Relay: gleiches Profil wie für alle Server,
/// optional zusätzlich mit Schlüssel-Pin.
pub fn relay_client_config(trust: &Trust, pin: Option<[u8; 32]>) -> Result<Arc<ClientConfig>> {
    let Some(pin) = pin else {
        return client_config(trust);
    };
    let inner: Arc<dyn rustls::client::danger::ServerCertVerifier> = match trust {
        Trust::Platform => {
            Arc::new(rustls_platform_verifier::Verifier::new(provider()).map_err(|_| Error::Tls)?)
        }
        Trust::Roots(certs) => {
            let mut roots = RootCertStore::empty();
            for c in certs {
                roots.add(c.clone()).map_err(|_| Error::Tls)?;
            }
            rustls::client::WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider())
                .build()
                .map_err(|_| Error::Tls)?
        }
    };
    let mut config = ClientConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
        .map_err(|_| Error::Tls)?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(PinnedVerifier { inner, pin }))
        .with_no_client_auth();
    config.resumption = rustls::client::Resumption::disabled();
    Ok(Arc::new(config))
}
