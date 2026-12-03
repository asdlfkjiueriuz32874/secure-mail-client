//! SMTP-Verbindungstests gegen einen nachgestellten Server mit Test-CA.

use mailkern::Error;
use mailkern::account::{Security, Server};
use mailkern::smtp;
use mailkern::tls::Trust;
use testserver::smtp::{Config, Misbehavior, Mode, SmtpServer};
use testserver::{HOST, TestCa, random_secret};

struct U {
    ca: TestCa,
    user: String,
    password: String,
}

fn u() -> U {
    U {
        ca: TestCa::new("Test-CA SMTP"),
        user: "alice@example.org".into(),
        password: random_secret(),
    }
}

impl U {
    async fn server(&self, mode: Mode, names: &[&str], m: Misbehavior) -> SmtpServer {
        SmtpServer::start(Config {
            mode,
            tls: self.ca.server_config(names),
            user: self.user.clone(),
            password: self.password.clone(),
            misbehavior: m,
        })
        .await
    }
    fn trust(&self) -> Trust {
        Trust::Roots(vec![self.ca.root()])
    }
}

fn ziel(port: u16, security: Security) -> Server {
    Server {
        host: HOST.into(),
        port,
        security,
    }
}

#[tokio::test]
async fn smtps_anmeldung() {
    let u = u();
    let s = u
        .server(Mode::ImplicitTls, &[HOST], Misbehavior::None)
        .await;
    smtp::test_login(
        &ziel(s.port(), Security::Tls),
        &u.user,
        &u.password,
        &u.trust(),
    )
    .await
    .expect("SMTPS-Anmeldung");
    assert_eq!(s.log().auths, 1);
}

#[tokio::test]
async fn submission_mit_starttls() {
    let u = u();
    let s = u.server(Mode::StartTls, &[HOST], Misbehavior::None).await;
    smtp::test_login(
        &ziel(s.port(), Security::StartTls),
        &u.user,
        &u.password,
        &u.trust(),
    )
    .await
    .expect("STARTTLS-Anmeldung");
    let log = s.log();
    assert_eq!(log.auths, 1);
    assert!(!log.auth_in_plaintext);
    // Kein Rechnername im EHLO (vor und nach STARTTLS).
    assert_eq!(log.hello.len(), 2);
    assert!(
        log.hello.iter().all(|h| h == "[127.0.0.1]"),
        "{:?}",
        log.hello
    );
}

#[tokio::test]
async fn ohne_starttls_keine_anmeldung() {
    let u = u();
    let s = u
        .server(Mode::StartTls, &[HOST], Misbehavior::NoStartTls)
        .await;
    let r = smtp::test_login(
        &ziel(s.port(), Security::StartTls),
        &u.user,
        &u.password,
        &u.trust(),
    )
    .await;
    assert!(r.is_err());
    let log = s.log();
    assert!(
        !log.auth_in_plaintext,
        "AUTH darf nie unverschlüsselt gesendet werden"
    );
    assert_eq!(log.auths + log.failed_auths, 0);
}

#[tokio::test]
async fn falscher_dienstname_smtp() {
    let u = u();
    let s = u
        .server(
            Mode::ImplicitTls,
            &["smtp.anderer.example.org"],
            Misbehavior::None,
        )
        .await;
    let r = smtp::test_login(
        &ziel(s.port(), Security::Tls),
        &u.user,
        &u.password,
        &u.trust(),
    )
    .await;
    assert!(
        matches!(r, Err(Error::Certificate) | Err(Error::Tls)),
        "{:?}",
        r.err()
    );
    let log = s.log();
    assert_eq!(log.auths + log.failed_auths, 0);
}

#[tokio::test]
async fn unbekannte_ca_smtp() {
    let u = u();
    let s = u
        .server(Mode::ImplicitTls, &[HOST], Misbehavior::None)
        .await;
    let r = smtp::test_login(
        &ziel(s.port(), Security::Tls),
        &u.user,
        &u.password,
        &Trust::Roots(vec![TestCa::new("Fremd").root()]),
    )
    .await;
    assert!(matches!(r, Err(Error::Certificate)), "{:?}", r.err());
    let log = s.log();
    assert_eq!(log.auths + log.failed_auths, 0);
}

#[tokio::test]
async fn falsches_passwort_smtp() {
    let u = u();
    let s = u
        .server(Mode::ImplicitTls, &[HOST], Misbehavior::None)
        .await;
    let r = smtp::test_login(
        &ziel(s.port(), Security::Tls),
        &u.user,
        &random_secret(),
        &u.trust(),
    )
    .await;
    assert!(matches!(r, Err(Error::LoginRejected)), "{:?}", r.err());
}
