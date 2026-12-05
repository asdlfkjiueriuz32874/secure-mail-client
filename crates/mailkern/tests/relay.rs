//! Tunnel über den Relay (`smc-relay.v1`) für IMAP, SMTP und HTTPS (DAV).
//! Die Einstellung ist prozessweit; die Tests laufen deshalb nacheinander.
//! Nur synthetische Konten; Token und Passwörter werden je Lauf erzeugt.

use std::sync::Arc;

use mailkern::Error;
use mailkern::account::{Security, Server};
use mailkern::dav::client::{DavClient, parse_base};
use mailkern::relay::{self, Mode, RelayConfig};
use mailkern::tls::{self, Trust};
use mailkern::{imap, smtp};
use testserver::http::{HttpServer, Reply};
use testserver::relay::{Config as RelayCfg, RelayServer};
use testserver::{HOST, TestCa, random_secret};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use zeroize::Zeroizing;

static SERIELL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct U {
    ca: TestCa,
    user: String,
    password: String,
    token: String,
}

fn u() -> U {
    U {
        ca: TestCa::new("Test-CA Relay"),
        user: "alice@example.org".into(),
        password: random_secret(),
        // Mindestens 20 Zeichen, je Lauf erzeugt.
        token: format!("{}{}", random_secret(), random_secret()),
    }
}

impl U {
    fn trust(&self) -> Trust {
        Trust::Roots(vec![self.ca.root()])
    }

    async fn relay(&self, forbidden_ports: Vec<u16>) -> RelayServer {
        RelayServer::start(RelayCfg {
            tls: Some(self.ca.server_config(&[HOST])),
            token: self.token.clone(),
            forbidden_ports,
        })
        .await
    }

    fn use_relay(&self, r: &RelayServer) {
        let c = RelayConfig::new(&r.url(), &self.token, None, self.trust()).unwrap();
        relay::set_mode(Mode::Relay(Arc::new(c)));
    }

    async fn imap(&self) -> testserver::imap::ImapServer {
        use testserver::imap::{Config, ImapServer, Misbehavior, Mode};
        ImapServer::start(Config {
            mode: Mode::ImplicitTls,
            tls: self.ca.server_config(&[HOST]),
            user: self.user.clone(),
            password: self.password.clone(),
            misbehavior: Misbehavior::None,
            store: Default::default(),
        })
        .await
    }

    async fn smtp(&self) -> testserver::smtp::SmtpServer {
        use testserver::smtp::{Config, Misbehavior, Mode, SmtpServer};
        SmtpServer::start(Config {
            mode: Mode::StartTls,
            tls: self.ca.server_config(&[HOST]),
            user: self.user.clone(),
            password: self.password.clone(),
            misbehavior: Misbehavior::None,
        })
        .await
    }
}

fn ziel(port: u16) -> Server {
    Server {
        host: HOST.into(),
        port,
        security: Security::Tls,
    }
}

/// Setzt die Einstellung nach jedem Test zurück, auch bei Fehlschlag.
struct Zurueck;
impl Drop for Zurueck {
    fn drop(&mut self) {
        relay::set_mode(Mode::Direct);
    }
}

// ------------------------------------------------------------- Normalfall

#[tokio::test]
async fn imap_laeuft_durch_den_relay() {
    let _g = SERIELL.lock().await;
    let _z = Zurueck;
    let u = u();
    let r = u.relay(vec![]).await;
    let s = u.imap().await;
    u.use_relay(&r);
    let mut sess = imap::connect(&ziel(s.port()), &u.user, &u.password, &u.trust())
        .await
        .expect("IMAP über Relay");
    sess.logout().await.unwrap();
    assert_eq!(r.targets(), vec![format!("{HOST}:{}", s.port())]);
    assert_eq!(s.log().logins, 1);
    assert_eq!(relay::status().state, "connected");
}

#[tokio::test]
async fn smtp_laeuft_durch_den_relay_mit_starttls() {
    let _g = SERIELL.lock().await;
    let _z = Zurueck;
    let u = u();
    let r = u.relay(vec![]).await;
    let s = u.smtp().await;
    u.use_relay(&r);
    let server = Server {
        host: HOST.into(),
        port: s.port(),
        security: Security::StartTls,
    };
    smtp::test_login(&server, &u.user, &u.password, &u.trust())
        .await
        .expect("SMTP über Relay");
    assert_eq!(r.targets(), vec![format!("{HOST}:{}", s.port())]);
    let log = s.log();
    assert_eq!(log.auths, 1);
    assert!(!log.auth_in_plaintext);
}

#[tokio::test]
async fn smtp_zertifikat_wird_gegen_echten_namen_geprueft() {
    let _g = SERIELL.lock().await;
    let _z = Zurueck;
    let u = u();
    let r = u.relay(vec![]).await;
    // Zertifikat nur für einen anderen Namen: Abbruch, auch durch den Tunnel.
    let s = testserver::smtp::SmtpServer::start(testserver::smtp::Config {
        mode: testserver::smtp::Mode::ImplicitTls,
        tls: u.ca.server_config(&["mail.example.org"]),
        user: u.user.clone(),
        password: u.password.clone(),
        misbehavior: testserver::smtp::Misbehavior::None,
    })
    .await;
    u.use_relay(&r);
    let e = smtp::test_login(&ziel(s.port()), &u.user, &u.password, &u.trust()).await;
    assert!(matches!(e, Err(Error::Certificate)), "{e:?}");
    assert_eq!(s.log().auths, 0);
}

#[tokio::test]
async fn dav_laeuft_ueber_den_lokalen_proxy() {
    let _g = SERIELL.lock().await;
    let _z = Zurueck;
    let u = u();
    let r = u.relay(vec![]).await;
    let h = HttpServer::start(u.ca.server_config(&[HOST])).await;
    h.route(
        "GET",
        "/dav/k/1.ics",
        Reply::ok("text/calendar", "BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n").header("ETag", "\"1\""),
    );
    u.use_relay(&r);
    let c = DavClient::new(
        &u.trust(),
        parse_base(&format!("{}/dav/", h.base())).unwrap(),
        &u.user,
        Zeroizing::new(u.password.clone()),
    )
    .unwrap();
    let got = c.get("/dav/k/1.ics").await.expect("DAV über Relay");
    assert!(got.is_some());
    assert_eq!(h.requests().len(), 1);
    let port = h.base().rsplit(':').next().unwrap().to_owned();
    assert_eq!(r.targets(), vec![format!("{HOST}:{port}")]);
    // Der Proxy lauscht nur lokal.
    assert!(
        relay::proxy_address()
            .unwrap()
            .starts_with("http://127.0.0.1:")
    );
}

#[tokio::test]
async fn zurueck_auf_direkt_verbindet_direkt() {
    let _g = SERIELL.lock().await;
    let _z = Zurueck;
    let u = u();
    let r = u.relay(vec![]).await;
    let s = u.imap().await;
    u.use_relay(&r);
    relay::set_mode(Mode::Direct);
    assert_eq!(relay::status().state, "off");
    assert!(relay::proxy_address().is_none());
    imap::connect(&ziel(s.port()), &u.user, &u.password, &u.trust())
        .await
        .expect("direkt");
    assert!(r.targets().is_empty());
}

#[tokio::test]
async fn probe_meldet_verbunden_und_getrennt() {
    let _g = SERIELL.lock().await;
    let _z = Zurueck;
    let u = u();
    let r = u.relay(vec![]).await;
    u.use_relay(&r);
    assert_eq!(relay::status().state, "unknown");
    assert!(relay::probe_current().await.unwrap());
    assert_eq!(relay::status().state, "connected");
    assert_eq!(r.sessions(), 1);
    drop(r);
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(relay::probe_current().await.is_err());
    let st = relay::status();
    assert_eq!(st.state, "disconnected");
    assert!(st.error.is_some());
}

#[tokio::test]
async fn lokaler_relay_ohne_tls_auf_loopback() {
    let _g = SERIELL.lock().await;
    let _z = Zurueck;
    let u = u();
    let r = RelayServer::start(RelayCfg {
        tls: None,
        token: u.token.clone(),
        forbidden_ports: vec![],
    })
    .await;
    let s = u.imap().await;
    assert!(r.url().starts_with("ws://"));
    let c = RelayConfig::new(&r.url(), &u.token, None, u.trust()).unwrap();
    relay::set_mode(Mode::Relay(Arc::new(c)));
    assert!(relay::probe_current().await.unwrap());
    let mut sess = imap::connect(&ziel(s.port()), &u.user, &u.password, &u.trust())
        .await
        .expect("IMAP über lokalen ws-Relay");
    sess.logout().await.unwrap();
    assert_eq!(r.targets(), vec![format!("{HOST}:{}", s.port())]);
    // TLS zum IMAP-Server bleibt.
    assert_eq!(s.log().tls_handshakes, 1);
}

#[tokio::test]
async fn wss_auf_lokalen_relay_ohne_tls_gibt_hinweis() {
    let _g = SERIELL.lock().await;
    let _z = Zurueck;
    let u = u();
    let r = RelayServer::start(RelayCfg {
        tls: None,
        token: u.token.clone(),
        forbidden_ports: vec![],
    })
    .await;
    let wss = r.url().replacen("ws://", "wss://", 1);
    let c = RelayConfig::new(&wss, &u.token, None, u.trust()).unwrap();
    relay::set_mode(Mode::Relay(Arc::new(c)));
    match relay::probe_current().await {
        Err(Error::RelayUnavailable(m)) => assert!(m.contains("ws://"), "{m}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(r.sessions(), 0);
}

#[tokio::test]
async fn ws_ohne_tls_nur_fuer_loopback() {
    let u = u();
    for bad in [
        "ws://relay.example.org",
        "ws://192.0.2.1:8080",
        "ws://localhost.example.org",
    ] {
        let e = RelayConfig::new(bad, &u.token, None, u.trust());
        assert!(matches!(e, Err(Error::InvalidInput(_))), "{bad}");
    }
}

// ------------------------------------------------- Fehlerfälle (Ausfall)

#[tokio::test]
async fn gesperrt_verbindet_nie_direkt() {
    let _g = SERIELL.lock().await;
    let _z = Zurueck;
    let u = u();
    let s = u.imap().await;
    let h = HttpServer::start(u.ca.server_config(&[HOST])).await;
    relay::set_mode(Mode::Blocked("Relay-Token fehlt"));
    let e = imap::connect(&ziel(s.port()), &u.user, &u.password, &u.trust()).await;
    assert!(matches!(e, Err(Error::RelayUnavailable(_))), "{e:?}");
    let e = smtp::test_login(&ziel(s.port()), &u.user, &u.password, &u.trust()).await;
    assert!(matches!(e, Err(Error::RelayUnavailable(_))), "{e:?}");
    let e = DavClient::new(
        &u.trust(),
        parse_base(&format!("{}/dav/", h.base())).unwrap(),
        &u.user,
        Zeroizing::new(u.password.clone()),
    );
    assert!(matches!(e, Err(Error::RelayUnavailable(_))));
    assert_eq!(s.log().tls_handshakes, 0);
    assert!(h.requests().is_empty());
    assert_eq!(relay::status().state, "disconnected");
}

#[tokio::test]
async fn relay_nicht_erreichbar_verbindet_nie_direkt() {
    let _g = SERIELL.lock().await;
    let _z = Zurueck;
    let u = u();
    let s = u.imap().await;
    let frei = std::net::TcpListener::bind((HOST, 0)).unwrap();
    let port = frei.local_addr().unwrap().port();
    drop(frei);
    let c = RelayConfig::new(&format!("wss://{HOST}:{port}"), &u.token, None, u.trust()).unwrap();
    relay::set_mode(Mode::Relay(Arc::new(c)));
    let e = imap::connect(&ziel(s.port()), &u.user, &u.password, &u.trust()).await;
    assert!(matches!(e, Err(Error::RelayUnavailable(_))), "{e:?}");
    assert_eq!(s.log().tls_handshakes, 0);
    assert_eq!(relay::status().state, "disconnected");
}

#[tokio::test]
async fn falsches_token_wird_abgelehnt() {
    let _g = SERIELL.lock().await;
    let _z = Zurueck;
    let u = u();
    let r = u.relay(vec![]).await;
    let s = u.imap().await;
    let falsch = format!("{}{}", random_secret(), random_secret());
    let c = RelayConfig::new(&r.url(), &falsch, None, u.trust()).unwrap();
    relay::set_mode(Mode::Relay(Arc::new(c)));
    let e = imap::connect(&ziel(s.port()), &u.user, &u.password, &u.trust()).await;
    assert!(matches!(e, Err(Error::RelayAuth)), "{e:?}");
    assert_eq!(r.rejected(), 1);
    assert!(r.targets().is_empty());
    assert_eq!(s.log().tls_handshakes, 0);
    assert_eq!(relay::status().state, "disconnected");
}

#[tokio::test]
async fn relay_mit_fremdem_zertifikat_wird_abgelehnt() {
    let _g = SERIELL.lock().await;
    let _z = Zurueck;
    let u = u();
    let r = u.relay(vec![]).await;
    let andere = TestCa::new("Andere CA");
    let c = RelayConfig::new(&r.url(), &u.token, None, Trust::Roots(vec![andere.root()])).unwrap();
    relay::set_mode(Mode::Relay(Arc::new(c)));
    let e = relay::probe_current().await;
    assert!(matches!(e, Err(Error::RelayUnavailable(_))), "{e:?}");
    // Das Token wurde nicht gesendet.
    assert_eq!(r.sessions(), 0);
    assert_eq!(r.rejected(), 0);
}

#[tokio::test]
async fn pin_passt_oder_bricht_ab() {
    let _g = SERIELL.lock().await;
    let _z = Zurueck;
    let u = u();
    let (cfg, cert) = u.ca.server_config_with_cert(&[HOST]);
    let r = RelayServer::start(RelayCfg {
        tls: Some(cfg),
        token: u.token.clone(),
        forbidden_ports: vec![],
    })
    .await;
    let pin: String = tls::spki_sha256(&cert)
        .unwrap()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let c = RelayConfig::new(&r.url(), &u.token, Some(&pin), u.trust()).unwrap();
    relay::set_mode(Mode::Relay(Arc::new(c)));
    relay::probe_current().await.expect("passender Pin");
    assert_eq!(r.sessions(), 1);

    // Gültiges Zertifikat, aber anderer Schlüssel: Abbruch vor dem Token.
    let falsch = "00".repeat(32);
    let c = RelayConfig::new(&r.url(), &u.token, Some(&falsch), u.trust()).unwrap();
    relay::set_mode(Mode::Relay(Arc::new(c)));
    let e = relay::probe_current().await;
    assert!(matches!(e, Err(Error::RelayUnavailable(_))), "{e:?}");
    assert_eq!(r.sessions(), 1);
    assert_eq!(relay::status().state, "disconnected");
}

#[tokio::test]
async fn gesperrtes_ziel_meldet_ablehnung() {
    let _g = SERIELL.lock().await;
    let _z = Zurueck;
    let u = u();
    let s = u.imap().await;
    let r = u.relay(vec![s.port()]).await;
    u.use_relay(&r);
    let e = imap::connect(&ziel(s.port()), &u.user, &u.password, &u.trust()).await;
    assert!(matches!(e, Err(Error::RelayRejected(_))), "{e:?}");
    assert_eq!(s.log().tls_handshakes, 0);
    // Relay selbst ist erreichbar.
    assert_eq!(relay::status().state, "connected");
}

#[tokio::test]
async fn lokaler_proxy_verlangt_zugangsdaten() {
    let _g = SERIELL.lock().await;
    let _z = Zurueck;
    let u = u();
    let r = u.relay(vec![]).await;
    let h = HttpServer::start(u.ca.server_config(&[HOST])).await;
    u.use_relay(&r);
    // Proxy starten.
    let _ = DavClient::new(
        &u.trust(),
        parse_base(&format!("{}/dav/", h.base())).unwrap(),
        &u.user,
        Zeroizing::new(u.password.clone()),
    )
    .unwrap();
    let addr = relay::proxy_address().unwrap();
    let addr = addr.trim_start_matches("http://").to_owned();
    let target = h.base().trim_start_matches("https://").to_owned();

    async fn ask(addr: &str, req: String) -> String {
        let mut c = tokio::net::TcpStream::connect(addr).await.unwrap();
        c.write_all(req.as_bytes()).await.unwrap();
        let mut buf = vec![0u8; 256];
        let n = c.read(&mut buf).await.unwrap();
        String::from_utf8_lossy(&buf[..n]).into_owned()
    }

    let ohne = ask(
        &addr,
        format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n\r\n"),
    )
    .await;
    assert!(ohne.starts_with("HTTP/1.1 407"), "{ohne}");
    let falsch = ask(
        &addr,
        format!("CONNECT {target} HTTP/1.1\r\nProxy-Authorization: Basic eDp5\r\n\r\n"),
    )
    .await;
    assert!(falsch.starts_with("HTTP/1.1 407"), "{falsch}");
    let get = ask(&addr, format!("GET https://{target}/ HTTP/1.1\r\n\r\n")).await;
    assert!(get.starts_with("HTTP/1.1 405"), "{get}");
    assert!(r.targets().is_empty());
    assert!(h.requests().is_empty());
}
