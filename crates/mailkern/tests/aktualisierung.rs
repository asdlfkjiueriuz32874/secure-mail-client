//! Aktualisierung (Feature 28): Release-Liste abfragen, Datei laden und per
//! SHA-256 prüfen – gegen einen nachgestellten HTTPS-Server mit Test-CA.
//! Negativfälle: falsche Prüfsumme, falsche Größe, Weiterleitung zu einem
//! fremden Host, nicht abrufbare Liste. Nur synthetische Daten.

use mailkern::tls::Trust;
use mailkern::update::{self, Release, Source, Target, Version};
use sha2::{Digest, Sha256};
use testserver::http::{HttpServer, Reply};
use testserver::{HOST, TestCa};

const LIST: &str = "/repos/beispiel/app/releases?per_page=30";

struct Env {
    server: HttpServer,
    source: Source,
    dir: tempfile::TempDir,
}

async fn env() -> Env {
    let ca = TestCa::new("Test-CA Aktualisierung");
    let server = HttpServer::start(ca.server_config(&[HOST])).await;
    let source = Source {
        api: format!("{}{LIST}", server.base()).parse().unwrap(),
        download_prefix: format!("{}/dl/", server.base()),
        hosts: vec![HOST.to_owned()],
        trust: Trust::Roots(vec![ca.root()]),
    };
    Env {
        server,
        source,
        dir: tempfile::tempdir().unwrap(),
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Paketinhalt je Lauf zufällig, damit kein fester Inhalt geprüft wird.
fn payload() -> Vec<u8> {
    let mut v = b"PAKET:".to_vec();
    v.extend_from_slice(testserver::random_secret().as_bytes());
    v.extend(std::iter::repeat_n(b'x', 70_000));
    v
}

impl Env {
    /// Release-Liste mit einer Version; `announced` = angekündigte Größe,
    /// `hash` = Prüfsumme im Release-Text.
    fn publish(
        &self,
        tag: &str,
        target: Target,
        data: &[u8],
        announced: u64,
        hash: &str,
    ) -> String {
        let name = target.asset_name(Version::parse(tag).unwrap());
        let url = format!("{}{tag}/{name}", self.source.download_prefix);
        let body = format!("Unsigniert.\n\nSHA-256:\n```\n{hash}  {name}\n```\n");
        let list = serde_json::json!([{
            "tag_name": tag, "draft": false, "prerelease": true, "body": body,
            "assets": [{ "name": name, "size": announced, "browser_download_url": url }],
        }]);
        self.server.route(
            "GET",
            LIST,
            Reply::ok("application/json", serde_json::to_vec(&list).unwrap()),
        );
        self.server.route(
            "GET",
            &format!("/dl/{tag}/{name}"),
            Reply::ok("application/octet-stream", data.to_vec()),
        );
        format!("/dl/{tag}/{name}")
    }

    async fn found(&self, current: Version, target: Target) -> Release {
        update::check(&self.source, current, target)
            .await
            .unwrap()
            .expect("Update erwartet")
    }
}

#[tokio::test]
async fn laden_pruefen_und_ablegen() {
    let e = env().await;
    let data = payload();
    let t = Target::LinuxAppImage;
    e.publish(
        "0.0.21",
        t,
        &data,
        data.len() as u64,
        &hex(&Sha256::digest(&data)),
    );

    // Gleiche Version: nichts.
    assert_eq!(
        update::check(&e.source, Version(0, 0, 21), t)
            .await
            .unwrap(),
        None
    );
    let r = e.found(Version(0, 0, 20), t).await;
    assert_eq!(r.version, Version(0, 0, 21));

    let dir = e.dir.path().join("update");
    let staged = update::download(&e.source, &r, &dir).await.unwrap();
    assert_eq!(staged.version, "0.0.21");
    assert_eq!(update::staged(&dir), Some(staged.clone()));
    let path = update::verify(&dir, &staged).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), data);
    assert!(!dir.join("download.part").exists());
    // Anfrage an die GitHub-API mit passendem Accept.
    let req = e
        .server
        .requests()
        .into_iter()
        .find(|q| q.target == LIST)
        .unwrap();
    assert_eq!(req.header("accept"), Some("application/vnd.github+json"));
}

#[tokio::test]
async fn falsche_pruefsumme_wird_verworfen() {
    let e = env().await;
    let data = payload();
    let t = Target::MacUniversal;
    let other = hex(&Sha256::digest(b"anderer Inhalt"));
    e.publish("0.1.0", t, &data, data.len() as u64, &other);
    let r = e.found(Version(0, 0, 99), t).await;
    let dir = e.dir.path().join("update");
    let err = update::download(&e.source, &r, &dir).await.unwrap_err();
    assert!(err.to_string().contains("Prüfsumme"), "{err}");
    assert_eq!(update::staged(&dir), None);
    assert!(!dir.join(&r.asset).exists());
    assert!(!dir.join("download.part").exists());
}

#[tokio::test]
async fn falsche_groesse_wird_verworfen() {
    let e = env().await;
    let data = payload();
    let t = Target::WindowsSetup;
    let sum = hex(&Sha256::digest(&data));
    // Angekündigt kleiner bzw. größer als geliefert.
    for announced in [data.len() as u64 - 1, data.len() as u64 + 1] {
        e.publish("0.0.30", t, &data, announced, &sum);
        let r = e.found(Version(0, 0, 1), t).await;
        let dir = e.dir.path().join("update");
        let err = update::download(&e.source, &r, &dir).await.unwrap_err();
        assert!(err.to_string().contains("Größe"), "{err}");
        assert_eq!(update::staged(&dir), None);
    }
}

#[tokio::test]
async fn weiterleitung_nur_zu_erlaubten_hosts() {
    let e = env().await;
    let data = payload();
    let t = Target::LinuxTarball;
    let path = e.publish(
        "0.0.40",
        t,
        &data,
        data.len() as u64,
        &hex(&Sha256::digest(&data)),
    );
    let r = e.found(Version(0, 0, 1), t).await;
    let dir = e.dir.path().join("update");

    // Gleicher Host: wird verfolgt.
    let target = format!("/speicher{path}");
    e.server.route(
        "GET",
        &target,
        Reply::ok("application/octet-stream", data.clone()),
    );
    e.server.route(
        "GET",
        &path,
        Reply::status(302).header("Location", &format!("{}{target}", e.server.base())),
    );
    update::download(&e.source, &r, &dir).await.unwrap();

    // Fremder Host (gleicher Server, aber über die IP): wird nicht verfolgt.
    e.server.route(
        "GET",
        &path,
        Reply::status(302).header(
            "Location",
            &format!("https://127.0.0.1:{}{target}", e.server.port()),
        ),
    );
    assert!(update::download(&e.source, &r, &dir).await.is_err());
    assert_eq!(update::staged(&dir), None);

    // Klartext-HTTP: nie.
    e.server.route(
        "GET",
        &path,
        Reply::status(302).header(
            "Location",
            &format!("http://{HOST}:{}{target}", e.server.port()),
        ),
    );
    assert!(update::download(&e.source, &r, &dir).await.is_err());
}

#[tokio::test]
async fn nicht_abrufbare_liste_ist_ein_fehler_ohne_folgen() {
    let e = env().await;
    e.server.route("GET", LIST, Reply::status(403));
    assert!(
        update::check(&e.source, Version(0, 0, 1), Target::LinuxDeb)
            .await
            .is_err()
    );
    e.server.route(
        "GET",
        LIST,
        Reply::ok("application/json", b"<html>".to_vec()),
    );
    assert!(
        update::check(&e.source, Version(0, 0, 1), Target::LinuxDeb)
            .await
            .is_err()
    );
    // Nicht erlaubte Download-Adresse im Release: kein Update.
    let mut other = e.source.clone();
    other.download_prefix = "https://example.org/dl/".into();
    let data = payload();
    e.publish(
        "0.0.50",
        Target::LinuxDeb,
        &data,
        data.len() as u64,
        &hex(&Sha256::digest(&data)),
    );
    assert_eq!(
        update::check(&other, Version(0, 0, 1), Target::LinuxDeb)
            .await
            .unwrap(),
        None
    );
}
