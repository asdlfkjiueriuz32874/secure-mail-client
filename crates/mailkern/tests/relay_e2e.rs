//! Ende-zu-Ende gegen den echten Relay (Go, Repository secure-mail-relay).
//!
//! Läuft nur mit gesetztem `SMC_RELAY_BIN` (Pfad zum gebauten `smc-relay`),
//! sonst wird der Test übersprungen:
//!
//! ```text
//! (cd ../secure-mail-relay && go build -o /tmp/smc-relay ./cmd/smc-relay)
//! SMC_RELAY_BIN=/tmp/smc-relay cargo test -p mailkern --test relay_e2e -- --nocapture
//! ```
//!
//! Zertifikate, Token und Passwörter entstehen je Lauf. Der Relay erlaubt
//! hier ausnahmsweise private Ziele (`allow_private`), damit die lokalen
//! Testserver erreichbar sind.

use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use mailkern::account::{Security, Server};
use mailkern::dav::client::{DavClient, parse_base};
use mailkern::relay::{self, Mode, RelayConfig};
use mailkern::tls::Trust;
use mailkern::{Error, imap, smtp};
use sha2::{Digest, Sha256};
use testserver::http::{HttpServer, Reply};
use testserver::{HOST, TestCa, random_secret};
use zeroize::Zeroizing;

static SERIELL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Relay(Child);
impl Drop for Relay {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn free_port() -> u16 {
    std::net::TcpListener::bind((HOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[tokio::test]
async fn echter_relay_imap_smtp_dav_und_keepalive() {
    let Ok(bin) = std::env::var("SMC_RELAY_BIN") else {
        eprintln!("SMC_RELAY_BIN nicht gesetzt: übersprungen");
        return;
    };
    let _g = SERIELL.lock().await;
    let ca = TestCa::new("Test-CA E2E");
    let user = "alice@example.org".to_owned();
    let password = random_secret();
    let token = format!("{}{}", random_secret(), random_secret());

    let imap_srv = testserver::imap::ImapServer::start(testserver::imap::Config {
        mode: testserver::imap::Mode::ImplicitTls,
        tls: ca.server_config(&[HOST]),
        user: user.clone(),
        password: password.clone(),
        misbehavior: testserver::imap::Misbehavior::None,
        store: Default::default(),
    })
    .await;
    let smtp_srv = testserver::smtp::SmtpServer::start(testserver::smtp::Config {
        mode: testserver::smtp::Mode::StartTls,
        tls: ca.server_config(&[HOST]),
        user: user.clone(),
        password: password.clone(),
        misbehavior: testserver::smtp::Misbehavior::None,
    })
    .await;
    let http = HttpServer::start(ca.server_config(&[HOST])).await;
    http.route(
        "GET",
        "/dav/k/1.ics",
        Reply::ok("text/calendar", "BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n"),
    );
    let http_port: u16 = http.base().rsplit(':').next().unwrap().parse().unwrap();

    let dir = tempfile::tempdir().unwrap();
    let (cert, key) = ca.server_pem(&[HOST]);
    std::fs::write(dir.path().join("cert.pem"), cert).unwrap();
    std::fs::write(dir.path().join("key.pem"), key).unwrap();
    let port = free_port();
    let cfg = serde_json::json!({
        "listen": format!("127.0.0.1:{port}"),
        "tls_cert": dir.path().join("cert.pem"),
        "tls_key": dir.path().join("key.pem"),
        "tokens": [{ "name": "e2e", "sha256": hex(&Sha256::digest(token.as_bytes())) }],
        "allowed_ports": [imap_srv.port(), smtp_srv.port(), http_port],
        "allowed_hosts": [],
        "allow_private": true,
        "max_per_token": 20,
        "max_total": 50,
        "idle_timeout": "45s",
        "max_duration": "1h",
        "dial_timeout": "5s"
    });
    std::fs::write(dir.path().join("relay.json"), cfg.to_string()).unwrap();
    let _relay = Relay(
        Command::new(bin)
            .args(["serve", "-config"])
            .arg(dir.path().join("relay.json"))
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("Relay starten"),
    );
    let url = format!("wss://{HOST}:{port}");
    let trust = Trust::Roots(vec![ca.root()]);
    let c = RelayConfig::new(&url, &token, None, trust.clone()).unwrap();
    relay::set_mode(Mode::Relay(Arc::new(c)));

    // Warten, bis der Relay lauscht.
    let mut up = false;
    for _ in 0..50 {
        if relay::probe_current().await.is_ok() {
            up = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(up, "Relay nicht erreichbar: {:?}", relay::status());
    assert_eq!(relay::status().state, "connected");

    // IMAP
    let imap_server = Server {
        host: HOST.into(),
        port: imap_srv.port(),
        security: Security::Tls,
    };
    let mut sess = imap::connect(&imap_server, &user, &password, &trust)
        .await
        .expect("IMAP");
    assert_eq!(imap_srv.log().logins, 1);

    // SMTP mit STARTTLS
    let smtp_server = Server {
        host: HOST.into(),
        port: smtp_srv.port(),
        security: Security::StartTls,
    };
    smtp::test_login(&smtp_server, &user, &password, &trust)
        .await
        .expect("SMTP");
    assert_eq!(smtp_srv.log().auths, 1);

    // DAV über den lokalen Proxy
    let dav = DavClient::new(
        &trust,
        parse_base(&format!("{}/dav/", http.base())).unwrap(),
        &user,
        Zeroizing::new(password.clone()),
    )
    .unwrap();
    assert!(dav.get("/dav/k/1.ics").await.expect("DAV").is_some());

    // Gesperrter Port: Relay lehnt ab, keine Direktverbindung.
    let other = free_port();
    let e = imap::connect(
        &Server {
            host: HOST.into(),
            port: other,
            security: Security::Tls,
        },
        &user,
        &password,
        &trust,
    )
    .await;
    assert!(matches!(e, Err(Error::RelayRejected(_))), "{e:?}");

    // Falsches Token
    let falsch = format!("{}{}", random_secret(), random_secret());
    let c = RelayConfig::new(&url, &falsch, None, trust.clone()).unwrap();
    let e = relay::probe(&c).await;
    assert!(matches!(e, Err(Error::RelayAuth)), "{e:?}");

    // Keepalive: Der Relay trennt nach 45 s ohne Frames; die Pings des
    // Clients (alle 30 s) halten die IMAP-Sitzung offen.
    if std::env::var("SMC_RELAY_E2E_KEEPALIVE").is_ok() {
        tokio::time::sleep(Duration::from_secs(55)).await;
        sess.noop()
            .await
            .expect("Sitzung nach 55 s ohne Daten noch offen");
    }
    sess.logout().await.unwrap();
    relay::set_mode(Mode::Direct);
}

/// Lokaler Relay ohne TLS (`ws://127.0.0.1`), wie in der Anleitung zum
/// lokalen Testen. Läuft nach dem ersten Test (prozessweite Einstellung).
#[tokio::test]
async fn echter_relay_lokal_ohne_tls() {
    let Ok(bin) = std::env::var("SMC_RELAY_BIN") else {
        eprintln!("SMC_RELAY_BIN nicht gesetzt: übersprungen");
        return;
    };
    let _g = SERIELL.lock().await;
    let ca = TestCa::new("Test-CA E2E lokal");
    let user = "bob@example.org".to_owned();
    let password = random_secret();
    let token = format!("{}{}", random_secret(), random_secret());
    let imap_srv = testserver::imap::ImapServer::start(testserver::imap::Config {
        mode: testserver::imap::Mode::ImplicitTls,
        tls: ca.server_config(&[HOST]),
        user: user.clone(),
        password: password.clone(),
        misbehavior: testserver::imap::Misbehavior::None,
        store: Default::default(),
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let port = free_port();
    let cfg = serde_json::json!({
        "listen": format!("127.0.0.1:{port}"),
        "tokens": [{ "name": "lokal", "sha256": hex(&Sha256::digest(token.as_bytes())) }],
        "allowed_ports": [imap_srv.port()],
        "allow_private": true
    });
    std::fs::write(dir.path().join("relay.json"), cfg.to_string()).unwrap();
    let _relay = Relay(
        Command::new(bin)
            .args(["serve", "-config"])
            .arg(dir.path().join("relay.json"))
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("Relay starten"),
    );
    let trust = Trust::Roots(vec![ca.root()]);
    let c = RelayConfig::new(
        &format!("ws://127.0.0.1:{port}"),
        &token,
        None,
        trust.clone(),
    )
    .unwrap();
    relay::set_mode(Mode::Relay(Arc::new(c)));
    let mut up = false;
    for _ in 0..50 {
        if relay::probe_current().await.is_ok() {
            up = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(up, "Relay nicht erreichbar: {:?}", relay::status());
    let server = Server {
        host: HOST.into(),
        port: imap_srv.port(),
        security: Security::Tls,
    };
    let mut sess = imap::connect(&server, &user, &password, &trust)
        .await
        .expect("IMAP");
    sess.logout().await.unwrap();
    assert_eq!(imap_srv.log().logins, 1);
    relay::set_mode(Mode::Direct);
}

/// `GET /v1/config` gegen den echten Relay (lokal ohne TLS): Config je
/// Token, 401 mit falschem Token, 404 ohne Zuordnung.
#[tokio::test]
async fn echter_relay_config_abruf() {
    let Ok(bin) = std::env::var("SMC_RELAY_BIN") else {
        eprintln!("SMC_RELAY_BIN nicht gesetzt: übersprungen");
        return;
    };
    let _g = SERIELL.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let port = free_port();
    let token = format!("{}{}", random_secret(), random_secret());
    let ohne = format!("{}{}", random_secret(), random_secret());
    let pw = random_secret();
    let client_cfg = serde_json::json!({
        "version": 1,
        "accounts": [{
            "id": "alice-mail", "name": "Alice", "email": "alice@example.org",
            "username": "alice", "password": pw,
            "imap": {"host": "imap.example.org", "port": 993, "security": "tls"},
            "smtp": {"host": "smtp.example.org", "port": 465, "security": "tls"}
        }],
        "dav": [{"id": "alice-dav", "name": "Kalender", "url": "https://dav.example.org/", "username": "alice", "password": pw}]
    });
    std::fs::write(dir.path().join("alice.json"), client_cfg.to_string()).unwrap();
    let cfg = serde_json::json!({
        "listen": format!("127.0.0.1:{port}"),
        "tokens": [
            { "name": "alice", "sha256": hex(&Sha256::digest(token.as_bytes())) },
            { "name": "ohne", "sha256": hex(&Sha256::digest(ohne.as_bytes())) }
        ],
        "configs": { "alice": dir.path().join("alice.json") }
    });
    std::fs::write(dir.path().join("relay.json"), cfg.to_string()).unwrap();
    let _relay = Relay(
        Command::new(bin)
            .args(["serve", "-config"])
            .arg(dir.path().join("relay.json"))
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("Relay starten"),
    );
    let url = format!("ws://127.0.0.1:{port}");
    let mit = |t: &str| RelayConfig::new(&url, t, None, Trust::Platform).unwrap();
    let mut data = None;
    for _ in 0..50 {
        if let Ok(d) = relay::fetch_config(&mit(&token)).await {
            data = Some(d);
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let c = mailkern::autoconfig::parse(&data.expect("Relay nicht erreichbar")).unwrap();
    assert_eq!(c.accounts[0].password.as_str(), pw);
    assert_eq!(c.dav[0].id, "alice-dav");
    let falsch = format!("{}{}", random_secret(), random_secret());
    assert!(matches!(
        relay::fetch_config(&mit(&falsch)).await,
        Err(Error::RelayAuth)
    ));
    assert!(matches!(
        relay::fetch_config(&mit(&ohne)).await,
        Err(Error::InvalidInput(_))
    ));
}
