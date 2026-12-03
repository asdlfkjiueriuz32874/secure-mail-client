//! Verbindungstests gegen nachgestellte Server mit Test-CA.
//! Nur synthetische Konten; Passwörter werden je Lauf erzeugt.

use mailkern::Error;
use mailkern::account::{Security, Server};
use mailkern::imap;
use mailkern::tls::Trust;
use testserver::imap::{Config, ImapServer, Misbehavior, Mode};
use testserver::{HOST, TestCa, random_secret};

struct Umgebung {
    ca: TestCa,
    user: String,
    password: String,
}

fn umgebung() -> Umgebung {
    Umgebung {
        ca: TestCa::new("Test-CA Secure Mailclient"),
        user: "alice@example.org".into(),
        password: random_secret(),
    }
}

impl Umgebung {
    async fn server(&self, mode: Mode, names: &[&str], misbehavior: Misbehavior) -> ImapServer {
        ImapServer::start(Config {
            mode,
            tls: self.ca.server_config(names),
            user: self.user.clone(),
            password: self.password.clone(),
            misbehavior,
            store: Default::default(),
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

// ------------------------------------------------------------- Normalfall

#[tokio::test]
async fn imaps_anmeldung_erfolgreich() {
    let u = umgebung();
    let s = u
        .server(Mode::ImplicitTls, &[HOST], Misbehavior::None)
        .await;
    let mut sess = imap::connect(
        &ziel(s.port(), Security::Tls),
        &u.user,
        &u.password,
        &u.trust(),
    )
    .await
    .expect("Anmeldung über IMAPS");
    sess.logout().await.unwrap();
    assert_eq!(s.log().logins, 1);
}

#[tokio::test]
async fn starttls_anmeldung_erst_nach_tls() {
    let u = umgebung();
    let s = u.server(Mode::StartTls, &[HOST], Misbehavior::None).await;
    let mut sess = imap::connect(
        &ziel(s.port(), Security::StartTls),
        &u.user,
        &u.password,
        &u.trust(),
    )
    .await
    .expect("Anmeldung über STARTTLS");
    sess.logout().await.unwrap();
    let log = s.log();
    assert_eq!(log.logins, 1);
    assert_eq!(log.tls_handshakes, 1);
    assert!(!log.login_in_plaintext);
}

// ------------------------------------------------------------- Negativfälle

#[tokio::test]
async fn falsches_passwort_wird_gemeldet() {
    let u = umgebung();
    let s = u
        .server(Mode::ImplicitTls, &[HOST], Misbehavior::None)
        .await;
    let r = imap::connect(
        &ziel(s.port(), Security::Tls),
        &u.user,
        &random_secret(),
        &u.trust(),
    )
    .await;
    assert!(matches!(r, Err(Error::LoginRejected)), "{:?}", r.err());
    assert_eq!(s.log().failed_logins, 1);
}

#[tokio::test]
async fn falscher_dienstname_bricht_vor_anmeldung_ab() {
    let u = umgebung();
    let s = u
        .server(
            Mode::ImplicitTls,
            &["imap.anderer.example.org"],
            Misbehavior::None,
        )
        .await;
    let r = imap::connect(
        &ziel(s.port(), Security::Tls),
        &u.user,
        &u.password,
        &u.trust(),
    )
    .await;
    assert!(matches!(r, Err(Error::Certificate)), "{:?}", r.err());
    let log = s.log();
    assert_eq!(log.logins + log.failed_logins, 0);
}

#[tokio::test]
async fn unbekannte_ca_bricht_vor_anmeldung_ab() {
    let u = umgebung();
    let s = u
        .server(Mode::ImplicitTls, &[HOST], Misbehavior::None)
        .await;
    let fremde_ca = TestCa::new("Fremde CA");
    let r = imap::connect(
        &ziel(s.port(), Security::Tls),
        &u.user,
        &u.password,
        &Trust::Roots(vec![fremde_ca.root()]),
    )
    .await;
    assert!(matches!(r, Err(Error::Certificate)), "{:?}", r.err());
    let log = s.log();
    assert_eq!(log.logins + log.failed_logins, 0);
}

#[tokio::test]
async fn systemvertrauen_lehnt_test_ca_ab() {
    // Ohne ausdrücklichen Vertrauensanker gilt die Test-CA nicht.
    let u = umgebung();
    let s = u
        .server(Mode::ImplicitTls, &[HOST], Misbehavior::None)
        .await;
    let r = imap::connect(
        &ziel(s.port(), Security::Tls),
        &u.user,
        &u.password,
        &Trust::Platform,
    )
    .await;
    assert!(r.is_err());
    let log = s.log();
    assert_eq!(log.logins + log.failed_logins, 0);
}

#[tokio::test]
async fn fehlendes_starttls_bricht_vor_anmeldung_ab() {
    let u = umgebung();
    let s = u
        .server(Mode::StartTls, &[HOST], Misbehavior::NoStartTls)
        .await;
    let r = imap::connect(
        &ziel(s.port(), Security::StartTls),
        &u.user,
        &u.password,
        &u.trust(),
    )
    .await;
    assert!(
        matches!(r, Err(Error::StartTlsUnavailable)),
        "{:?}",
        r.err()
    );
    let log = s.log();
    assert!(
        !log.login_in_plaintext,
        "Passwort darf nie im Klartext gesendet werden"
    );
    assert_eq!(log.logins + log.failed_logins, 0);
}

#[tokio::test]
async fn eingeschleuste_daten_nach_starttls_brechen_ab() {
    let u = umgebung();
    let s = u
        .server(Mode::StartTls, &[HOST], Misbehavior::InjectAfterStartTls)
        .await;
    let r = imap::connect(
        &ziel(s.port(), Security::StartTls),
        &u.user,
        &u.password,
        &u.trust(),
    )
    .await;
    assert!(
        r.is_err(),
        "Klartext nach STARTTLS-OK darf nicht akzeptiert werden"
    );
    let log = s.log();
    assert!(!log.login_in_plaintext);
    assert_eq!(log.logins, 0);
}

#[tokio::test]
async fn preauth_ohne_tls_wird_abgelehnt() {
    let u = umgebung();
    let s = u
        .server(Mode::StartTls, &[HOST], Misbehavior::PreauthGreeting)
        .await;
    let r = imap::connect(
        &ziel(s.port(), Security::StartTls),
        &u.user,
        &u.password,
        &u.trust(),
    )
    .await;
    assert!(matches!(r, Err(Error::Protocol)), "{:?}", r.err());
    assert!(!s.log().login_in_plaintext);
}

#[tokio::test]
async fn tls_auf_klartextport_scheitert_sauber() {
    // Konto auf TLS eingestellt, Server spricht aber STARTTLS-Klartext.
    let u = umgebung();
    let s = u.server(Mode::StartTls, &[HOST], Misbehavior::None).await;
    let r = imap::connect(
        &ziel(s.port(), Security::Tls),
        &u.user,
        &u.password,
        &u.trust(),
    )
    .await;
    assert!(r.is_err());
    assert!(!s.log().login_in_plaintext);
}

#[tokio::test]
async fn logindisabled_wird_als_abgelehnt_gemeldet() {
    let u = umgebung();
    let s = u
        .server(Mode::ImplicitTls, &[HOST], Misbehavior::LoginDisabled)
        .await;
    let r = imap::connect(
        &ziel(s.port(), Security::Tls),
        &u.user,
        &u.password,
        &u.trust(),
    )
    .await;
    assert!(matches!(r, Err(Error::LoginRejected)), "{:?}", r.err());
}

#[tokio::test]
async fn nicht_erreichbarer_server() {
    let u = umgebung();
    // Port eines gerade geschlossenen Listeners.
    let port = {
        let l = std::net::TcpListener::bind((HOST, 0)).unwrap();
        l.local_addr().unwrap().port()
    };
    let r = imap::connect(&ziel(port, Security::Tls), &u.user, &u.password, &u.trust()).await;
    assert!(matches!(r, Err(Error::Connect)), "{:?}", r.err());
}
