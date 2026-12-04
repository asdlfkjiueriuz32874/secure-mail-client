//! Etappe 17: Fremde Bilder der HTML-Ansicht nur auf Wunsch, nur HTTPS,
//! mit Grenzen; ohne Cookies und Referer. Nur synthetische Daten.

use std::collections::HashMap;

use mailkern::html_view::{self, MAX_IMAGE};
use mailkern::tls::Trust;
use testserver::http::{HttpServer, Reply};
use testserver::{HOST, TestCa};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01";

#[tokio::test]
async fn bilder_laden_mit_grenzen() {
    let ca = TestCa::new("Test-CA HTML-Ansicht");
    let server = HttpServer::start(ca.server_config(&[HOST])).await;
    let base = server.base();
    server.route("GET", "/logo.png", Reply::ok("image/png", PNG.to_vec()));
    // Als Bild ausgegeben, aber kein Bild (Signatur zählt, nicht der Typ).
    server.route(
        "GET",
        "/falsch.png",
        Reply::ok("image/png", b"<svg onload=1></svg>".to_vec()),
    );
    let mut gross = PNG.to_vec();
    gross.resize(MAX_IMAGE + 10, 0);
    server.route("GET", "/gross.png", Reply::ok("image/png", gross));
    server.route(
        "GET",
        "/weiter.png",
        Reply::status(302).header("Location", "http://example.org/p.png"),
    );

    let raw = format!(
        "From: a@example.org\r\nSubject: H\r\nContent-Type: text/html\r\n\r\n\
         <img src=\"{base}/logo.png\"><img src=\"{base}/falsch.png\"><img src=\"{base}/gross.png\">\
         <img src=\"{base}/weiter.png\"><img src=\"{base}/fehlt.png\">\r\n"
    );
    let p = html_view::prepare(raw.as_bytes()).unwrap().unwrap();
    // Ohne Wunsch keine einzige Anfrage.
    let ohne = html_view::finish(
        html_view::prepare(raw.as_bytes()).unwrap().unwrap(),
        &HashMap::new(),
    );
    assert_eq!(ohne.remote_images, 5);
    assert!(
        server.requests().is_empty(),
        "keine automatische Netzanfrage"
    );

    let trust = Trust::Roots(vec![ca.root()]);
    let fetched = html_view::fetch_images(&trust, &p.remote_urls())
        .await
        .unwrap();
    assert_eq!(fetched.len(), 1, "nur das echte, kleine Bild");
    let r = html_view::finish(p, &fetched);
    assert_eq!(r.loaded_images, 1);
    assert_eq!(r.html.matches("data:image/png;base64,").count(), 1);
    assert!(!r.html.contains(&base), "keine fremde Adresse im Dokument");
    // Weiterleitung auf HTTP wird nicht verfolgt; keine Cookies, kein Referer.
    for req in server.requests() {
        assert!(req.header("cookie").is_none());
        assert!(req.header("referer").is_none());
    }
}

#[tokio::test]
async fn fremdes_zertifikat_laedt_nichts() {
    let ca = TestCa::new("Test-CA HTML-Ansicht");
    let andere = TestCa::new("Andere CA");
    let server = HttpServer::start(ca.server_config(&[HOST])).await;
    server.route("GET", "/logo.png", Reply::ok("image/png", PNG.to_vec()));
    let urls = vec![format!("{}/logo.png", server.base())];
    let f = html_view::fetch_images(&Trust::Roots(vec![andere.root()]), &urls)
        .await
        .unwrap();
    assert!(f.is_empty());
}
