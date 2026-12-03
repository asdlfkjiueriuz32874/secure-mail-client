//! SMTP-Verbindung (Submission) mit striktem TLS über lettre.
//!
//! `Tls::Wrapper` = TLS ab dem ersten Byte (465), `Tls::Required` = STARTTLS
//! ist Pflicht (587); ohne erfolgreiches STARTTLS sendet lettre keine
//! Anmeldung. Eine unverschlüsselte Variante wird nie gebaut.

use std::net::Ipv4Addr;
use std::time::Duration;

use lettre::transport::smtp::authentication::{Credentials, Mechanism};
use lettre::transport::smtp::client::Tls;
use lettre::transport::smtp::extension::ClientId;
use lettre::{AsyncSmtpTransport, Tokio1Executor};

use crate::account::{Security, Server};
use crate::error::{Error, Result};
use crate::tls::{self, Trust};

const TIMEOUT: Duration = Duration::from_secs(30);

pub type Transport = AsyncSmtpTransport<Tokio1Executor>;

pub fn transport(
    server: &Server,
    username: &str,
    password: &str,
    trust: &Trust,
) -> Result<Transport> {
    let params = tls::smtp_parameters(&server.host, trust)?;
    let tls = match server.security {
        Security::Tls => Tls::Wrapper(params),
        Security::StartTls => Tls::Required(params),
    };
    Ok(
        AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(server.host.as_str())
            .port(server.port)
            // Nie den Rechnernamen senden: Adressliteral wie RFC 5321 4.1.4
            // für Clients ohne festen Namen vorsieht.
            .hello_name(ClientId::Ipv4(Ipv4Addr::LOCALHOST))
            .tls(tls)
            .credentials(Credentials::new(username.to_owned(), password.to_owned()))
            .authentication(vec![Mechanism::Plain, Mechanism::Login])
            .timeout(Some(TIMEOUT))
            .build(),
    )
}

/// Ordnet einen lettre-Fehler ein. Zertifikatsfehler werden über die
/// Fehlerkette erkannt (rustls-Fehler im io::Error).
pub fn classify(e: &lettre::transport::smtp::Error) -> Error {
    if let Some(tls_err) = find_rustls(e) {
        return match tls_err {
            rustls::Error::InvalidCertificate(_) | rustls::Error::NoCertificatesPresented => {
                Error::Certificate
            }
            _ => Error::Tls,
        };
    }
    if e.is_timeout() {
        return Error::Timeout;
    }
    if e.is_permanent() || e.is_transient() {
        // Antwortcodes 4xx/5xx beim Verbindungsaufbau: Anmeldung abgelehnt.
        return Error::LoginRejected;
    }
    if e.is_tls() {
        return Error::Tls;
    }
    if e.is_client() {
        // lettre meldet fehlendes STARTTLS bei `Tls::Required` als Client-Fehler.
        return Error::StartTlsUnavailable;
    }
    Error::Connect
}

fn find_rustls<'a>(e: &'a (dyn std::error::Error + 'static)) -> Option<&'a rustls::Error> {
    let mut cur: Option<&'a (dyn std::error::Error + 'static)> = Some(e);
    while let Some(err) = cur {
        if let Some(r) = err.downcast_ref::<rustls::Error>() {
            return Some(r);
        }
        if let Some(io) = err.downcast_ref::<std::io::Error>()
            && let Some(inner) = io.get_ref()
            && let Some(r) = inner.downcast_ref::<rustls::Error>()
        {
            return Some(r);
        }
        cur = err.source();
    }
    None
}

/// Verbindung und Anmeldung prüfen, ohne etwas zu senden.
pub async fn test_login(
    server: &Server,
    username: &str,
    password: &str,
    trust: &Trust,
) -> Result<()> {
    let t = transport(server, username, password, trust)?;
    match t.test_connection().await {
        Ok(true) => Ok(()),
        Ok(false) => Err(Error::Protocol),
        Err(e) => Err(classify(&e)),
    }
}
