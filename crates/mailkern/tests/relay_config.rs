//! Konfiguration vom Relay (`GET /v1/config`): Abruf über die geprüfte
//! Relay-Verbindung, Fehlerfälle, Prüfung des Inhalts, Schreibschutz der
//! verwalteten Einträge. Nur synthetische Daten.

use std::sync::Arc;

use mailkern::Error;
use mailkern::autoconfig::{self, Managed};
use mailkern::relay::{self, RelayConfig};
use mailkern::store::{Db, VaultDb};
use mailkern::tls::Trust;
use testserver::http::{HttpServer, Reply};
use testserver::{HOST, TestCa};
use tresor::{KdfParams, Vault};

fn config(pw: &str) -> String {
    format!(
        r#"{{"version":1,"accounts":[{{"id":"alice-mail","name":"Alice","email":"alice@example.org","username":"alice","password":"{pw}",
 "imap":{{"host":"imap.example.org","port":993,"security":"tls"}},"smtp":{{"host":"smtp.example.org","port":465,"security":"tls"}}}}],
 "dav":[{{"id":"alice-dav","name":"Kalender","url":"https://dav.example.org/","username":"alice","password":"{pw}"}}]}}"#
    )
}

struct Env {
    ca: TestCa,
    server: HttpServer,
    token: String,
}

async fn env() -> Env {
    let ca = TestCa::new("Test-CA Relay-Config");
    let server = HttpServer::start(ca.server_config(&[HOST])).await;
    Env {
        ca,
        server,
        token: testserver::random_secret(),
    }
}

impl Env {
    fn cfg(&self, path: &str) -> RelayConfig {
        RelayConfig::new(
            &format!("wss://{HOST}:{}{path}", self.server.port()),
            &self.token,
            None,
            Trust::Roots(vec![self.ca.root()]),
        )
        .unwrap()
    }
}

#[tokio::test]
async fn abruf_mit_token_und_pruefung() {
    let e = env().await;
    let pw = testserver::random_secret();
    e.server.route(
        "GET",
        "/v1/config",
        Reply::ok("application/json", config(&pw)),
    );
    let data = relay::fetch_config(&e.cfg("/v1/tunnel")).await.unwrap();
    let c = autoconfig::parse(&data).unwrap();
    assert_eq!(c.accounts[0].account.email, "alice@example.org");
    assert_eq!(c.accounts[0].password.as_str(), pw);
    assert_eq!(c.dav[0].url.as_str(), "https://dav.example.org/");
    // Anfrage: Token als Bearer, HTTP/1.0, Pfad passend zur Tunnel-Adresse.
    let r = e.server.requests().pop().unwrap();
    assert_eq!(r.target, "/v1/config");
    assert_eq!(
        r.header("authorization"),
        Some(format!("Bearer {}", e.token).as_str())
    );
    // Vorschau ohne Passwörter.
    let p = autoconfig::preview(&c, &Managed::default());
    assert!(!serde_json::to_string(&p).unwrap().contains(&pw));
}

#[tokio::test]
async fn pfad_hinter_proxy() {
    let e = env().await;
    e.server.route(
        "GET",
        "/relay/v1/config",
        Reply::ok("application/json", config("x-pw")),
    );
    relay::fetch_config(&e.cfg("/relay/v1/tunnel"))
        .await
        .unwrap();
    // Adresse ohne /v1/tunnel am Ende: kein Abruf.
    assert!(matches!(
        relay::fetch_config(&e.cfg("/anders")).await,
        Err(Error::InvalidInput(_))
    ));
}

#[tokio::test]
async fn fehlerfaelle() {
    let e = env().await;
    for (status, erwartet) in [
        (401, "auth"),
        (404, "keine"),
        (429, "nicht"),
        (500, "nicht"),
    ] {
        e.server.route("GET", "/v1/config", Reply::status(status));
        let r = relay::fetch_config(&e.cfg("/v1/tunnel")).await;
        match (erwartet, r) {
            ("auth", Err(Error::RelayAuth)) => {}
            ("keine", Err(Error::InvalidInput(m))) => assert!(m.contains("keine Konfiguration")),
            ("nicht", Err(Error::RelayUnavailable(_))) => {}
            (_, r) => panic!("{status}: {:?}", r.map(|_| ())),
        }
    }
    // Ungültiger Inhalt wird abgelehnt.
    e.server.route(
        "GET",
        "/v1/config",
        Reply::ok(
            "application/json",
            r#"{"version":1,"accounts":[{"id":"x"}]}"#,
        ),
    );
    let data = relay::fetch_config(&e.cfg("/v1/tunnel")).await.unwrap();
    assert!(autoconfig::parse(&data).is_err());
}

#[tokio::test]
async fn fremdes_zertifikat_wird_abgelehnt() {
    let e = env().await;
    e.server.route(
        "GET",
        "/v1/config",
        Reply::ok("application/json", config("x")),
    );
    let andere = TestCa::new("Andere CA");
    let cfg = RelayConfig::new(
        &format!("wss://{HOST}:{}/v1/tunnel", e.server.port()),
        &e.token,
        None,
        Trust::Roots(vec![andere.root()]),
    )
    .unwrap();
    assert!(matches!(
        relay::fetch_config(&cfg).await,
        Err(Error::RelayUnavailable(_))
    ));
    assert!(
        e.server.requests().is_empty(),
        "Token nie ohne gültiges TLS"
    );
}

#[test]
fn antwort_lesen() {
    let (s, b) =
        relay::parse_http_response(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nX: y\r\n\r\n{}MEHR")
            .unwrap();
    assert_eq!((s, b), (200, &b"{}"[..]));
    for kaputt in [
        &b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{}"[..],
        b"HTTP/1.1 200 OK\r\nContent-Length: 99\r\n\r\n{}",
        b"SMTP 200\r\n\r\n",
        b"HTTP/1.1 abc\r\n\r\n",
        b"HTTP/1.1 200 OK",
    ] {
        assert!(relay::parse_http_response(kaputt).is_err());
    }
}

#[test]
fn verwaltete_eintraege_sind_schreibgeschuetzt() {
    let tmp = tempfile::tempdir().unwrap();
    let vault = Arc::new(
        Vault::create(
            &tmp.path().join("t"),
            &testserver::random_secret(),
            KdfParams::RECOMMENDED,
        )
        .unwrap(),
    );
    let db = VaultDb::new(vault).unwrap();
    let mut m = Managed::default();
    m.accounts.insert("alice-mail".into(), "acc-1".into());
    m.dav.insert("alice-dav".into(), "dav-1".into());
    db.run(|c| autoconfig::save_managed(c, &m)).unwrap();
    assert_eq!(db.run(|c| autoconfig::managed(c)).unwrap(), m);
    assert!(
        db.run(|c| autoconfig::ensure_not_managed_account(c, "acc-1"))
            .is_err()
    );
    assert!(
        db.run(|c| autoconfig::ensure_not_managed_dav(c, "dav-1"))
            .is_err()
    );
    // Manuelle Einträge bleiben frei.
    db.run(|c| autoconfig::ensure_not_managed_account(c, "acc-2"))
        .unwrap();
    db.run(|c| autoconfig::ensure_not_managed_dav(c, "dav-2"))
        .unwrap();
}

/// Regressionstest (Issue #95): Der Relay schreibt eine nicht angegebene
/// Liste als `null`; das ist gültig und gilt als leer. Andere falsche Typen
/// bleiben ungültig.
#[test]
fn liste_null_gilt_als_leer() {
    let dav_only = br#"{"version":1,"accounts":null,"dav":[{"id":"wartungsfenster","name":"Wartungsfenster","url":"https://dav.example.org/calendars/cal01/1/","username":"cal01","password":"pw-zur-laufzeit"}]}"#;
    let c = autoconfig::parse(dav_only).unwrap();
    assert_eq!((c.accounts.len(), c.dav.len()), (0, 1));
    assert_eq!(c.dav[0].id, "wartungsfenster");
    let fehlt = br#"{"version":1,"dav":[{"id":"w","name":"W","url":"https://dav.example.org/","username":"u","password":"p"}]}"#;
    assert_eq!(autoconfig::parse(fehlt).unwrap().dav.len(), 1);
    for kaputt in [
        &br#"{"version":1,"accounts":{},"dav":[]}"#[..],
        br#"{"version":1,"accounts":"x"}"#,
        br#"{"version":1,"dav":[null]}"#,
    ] {
        assert!(
            autoconfig::parse(kaputt).is_err(),
            "{}",
            String::from_utf8_lossy(kaputt)
        );
    }
}
