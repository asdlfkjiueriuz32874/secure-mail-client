//! Schlüssel online suchen (WKD, keys.openpgp.org) und veröffentlichen,
//! gegen einen nachgestellten HTTPS-Server mit Test-CA. Nur synthetische
//! Schlüssel und Adressen.

use mailkern::Error;
use mailkern::openpgp::online::{self, Address, Directory, Source};
use mailkern::tls::Trust;
use openpgp::cert::prelude::*;
use openpgp::parse::Parse;
use openpgp::serialize::SerializeInto;
use sequoia_openpgp as openpgp;
use testserver::http::{HttpServer, Reply};
use testserver::{HOST, TestCa};

fn schluessel(uid: &str) -> Cert {
    CertBuilder::general_purpose(Some(uid))
        .generate()
        .unwrap()
        .0
}

struct Env {
    ca: TestCa,
    server: HttpServer,
}

async fn env() -> Env {
    let ca = TestCa::new("Test-CA Schlüsselsuche");
    let server = HttpServer::start(ca.server_config(&[HOST])).await;
    Env { ca, server }
}

impl Env {
    fn dir(&self) -> Directory {
        Directory::with_endpoints(
            &Trust::Roots(vec![self.ca.root()]),
            &self.server.base(),
            Some(&self.server.base()),
        )
        .unwrap()
    }

    /// Pfade (ohne Basis) der WKD-Anfragen für eine Adresse.
    fn wkd(&self, email: &str) -> [String; 2] {
        let a = Address::parse(email).unwrap();
        online::wkd_urls(&a, Some("")).unwrap()
    }
}

fn binaer(c: &Cert) -> Vec<u8> {
    c.clone().strip_secret_key_material().to_vec().unwrap()
}

fn armor(c: &Cert) -> Vec<u8> {
    c.clone()
        .strip_secret_key_material()
        .armored()
        .to_vec()
        .unwrap()
}

#[tokio::test]
async fn wkd_findet_schluessel_und_filtert_fremde_adressen() {
    let e = env().await;
    let gerd = schluessel("Gerd <gerd@example.org>");
    let fremd = schluessel("Mallory <mallory@example.org>");
    let mut body = binaer(&gerd);
    body.extend(binaer(&fremd));
    let [erweitert, _] = e.wkd("Gerd@Example.org");
    e.server.route(
        "GET",
        &erweitert,
        Reply::ok("application/octet-stream", body),
    );

    let found = e.dir().lookup("Gerd@Example.org").await.unwrap();
    assert_eq!(found.len(), 1, "nur Schlüssel mit der gesuchten Adresse");
    assert_eq!(found[0].cert.fingerprint(), gerd.fingerprint());
    assert_eq!(found[0].sources, vec![Source::Wkd]);
    // Erweiterte Methode zuerst; danach Schlüsselserver.
    let reqs = e.server.requests();
    assert_eq!(reqs[0].target, erweitert);
    assert!(
        reqs.iter()
            .any(|r| r.target == "/vks/v1/by-email/gerd%40example.org")
    );
}

#[tokio::test]
async fn direkte_methode_und_schluesselserver_zusammengefuehrt() {
    let e = env().await;
    let gerd = schluessel("Gerd <gerd@example.org>");
    let [_, direkt] = e.wkd("gerd@example.org");
    e.server.route(
        "GET",
        &direkt,
        Reply::ok("application/octet-stream", binaer(&gerd)),
    );
    e.server.route(
        "GET",
        "/vks/v1/by-email/gerd%40example.org",
        Reply::ok("application/pgp-keys", armor(&gerd)),
    );
    let found = e.dir().lookup("gerd@example.org").await.unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].sources, vec![Source::Wkd, Source::Keyserver]);
}

#[tokio::test]
async fn private_teile_werden_nie_uebernommen() {
    let e = env().await;
    let gerd = schluessel("Gerd <gerd@example.org>");
    e.server.route(
        "GET",
        "/vks/v1/by-email/gerd%40example.org",
        Reply::ok(
            "application/pgp-keys",
            gerd.as_tsk().armored().to_vec().unwrap(),
        ),
    );
    let found = e.dir().lookup("gerd@example.org").await.unwrap();
    assert_eq!(found.len(), 1);
    assert!(!found[0].cert.is_tsk());
}

#[tokio::test]
async fn nichts_gefunden_ist_kein_fehler() {
    let e = env().await;
    assert!(
        e.dir()
            .lookup("niemand@example.org")
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn zu_grosse_antworten_und_kaputte_daten() {
    let e = env().await;
    let gross = vec![b'x'; mailkern::openpgp::keystore::MAX_IMPORT + 1];
    let [erweitert, direkt] = e.wkd("gerd@example.org");
    for p in [
        erweitert,
        direkt,
        "/vks/v1/by-email/gerd%40example.org".to_string(),
    ] {
        e.server.route(
            "GET",
            &p,
            Reply::ok("application/octet-stream", gross.clone()),
        );
    }
    assert!(matches!(
        e.dir().lookup("gerd@example.org").await,
        Err(Error::Lookup)
    ));

    e.server.route(
        "GET",
        "/vks/v1/by-email/gerd%40example.org",
        Reply::ok(
            "application/pgp-keys",
            b"-----BEGIN PGP PUBLIC KEY BLOCK-----\nKaputt\n".to_vec(),
        ),
    );
    assert!(e.dir().lookup("gerd@example.org").await.unwrap().is_empty());
}

#[tokio::test]
async fn unbekannte_ca_bricht_ab() {
    let e = env().await;
    let andere = TestCa::new("Fremde CA");
    let dir = Directory::with_endpoints(
        &Trust::Roots(vec![andere.root()]),
        &e.server.base(),
        Some(&e.server.base()),
    )
    .unwrap();
    assert!(matches!(
        dir.lookup("gerd@example.org").await,
        Err(Error::Lookup)
    ));
}

#[tokio::test]
async fn ungueltige_adresse_ohne_anfrage() {
    let e = env().await;
    for a in ["kein-at", "a@b/../../etc", "a?b@example.org"] {
        assert!(matches!(
            e.dir().lookup(a).await,
            Err(Error::InvalidInput(_))
        ));
    }
    assert!(e.server.requests().is_empty());
}

#[tokio::test]
async fn veroeffentlichen_sendet_nur_den_oeffentlichen_teil() {
    let e = env().await;
    let alice = schluessel("Alice <alice@example.org>");
    let fpr = alice.fingerprint().to_hex();
    e.server.route(
        "POST",
        "/vks/v1/upload",
        Reply::ok(
            "application/json",
            format!(r#"{{"key_fpr":"{fpr}","status":{{"alice@example.org":"unpublished"}},"token":"t0ken"}}"#),
        ),
    );
    e.server.route(
        "POST",
        "/vks/v1/request-verify",
        Reply::ok(
            "application/json",
            format!(r#"{{"key_fpr":"{fpr}","status":{{"alice@example.org":"pending"}},"token":"t0ken"}}"#),
        ),
    );
    let st = e
        .dir()
        .publish(&alice, &["alice@example.org".to_string()])
        .await
        .unwrap();
    assert_eq!(
        st.addresses.get("alice@example.org").map(String::as_str),
        Some("pending")
    );
    assert_eq!(st.fingerprint, fpr.to_lowercase());

    let reqs = e.server.requests();
    assert_eq!(reqs.len(), 2);
    let upload: serde_json::Value = serde_json::from_slice(&reqs[0].body).unwrap();
    let keytext = upload["keytext"].as_str().unwrap();
    assert!(!keytext.contains("PRIVATE KEY"));
    let hochgeladen = Cert::from_bytes(keytext.as_bytes()).unwrap();
    assert!(!hochgeladen.is_tsk(), "nie private Teile hochladen");
    assert_eq!(hochgeladen.fingerprint(), alice.fingerprint());
    let verify: serde_json::Value = serde_json::from_slice(&reqs[1].body).unwrap();
    assert_eq!(verify["token"], "t0ken");
    assert_eq!(verify["addresses"][0], "alice@example.org");
}

#[tokio::test]
async fn bereits_veroeffentlicht_keine_weitere_bestaetigung() {
    let e = env().await;
    let alice = schluessel("Alice <alice@example.org>");
    let fpr = alice.fingerprint().to_hex();
    e.server.route(
        "POST",
        "/vks/v1/upload",
        Reply::ok(
            "application/json",
            format!(
                r#"{{"key_fpr":"{fpr}","status":{{"alice@example.org":"published"}},"token":"t"}}"#
            ),
        ),
    );
    let st = e
        .dir()
        .publish(&alice, &["alice@example.org".into()])
        .await
        .unwrap();
    assert_eq!(st.addresses["alice@example.org"], "published");
    assert_eq!(e.server.requests().len(), 1);
}

#[tokio::test]
async fn veroeffentlichen_fehler_vom_server() {
    let e = env().await;
    let alice = schluessel("Alice <alice@example.org>");
    e.server.route("POST", "/vks/v1/upload", Reply::status(500));
    assert!(matches!(
        e.dir().publish(&alice, &["alice@example.org".into()]).await,
        Err(Error::Publish)
    ));
}
