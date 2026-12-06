//! CalDAV/CardDAV gegen einen nachgestellten HTTPS-Server mit Test-CA:
//! Suche, Abgleich, Schreiben mit If-Match, Konflikte, Weiterleitungen,
//! Sperre. Nur synthetische Konten und Daten.

use std::sync::Arc;

use mailkern::Error;
use mailkern::dav::client::{CollectionKind, DavClient, parse_base};
use mailkern::dav::store::Pending;
use mailkern::dav::{self, ItemView, Outcome, store};
use mailkern::store::{Db, VaultDb};
use mailkern::tls::Trust;
use testserver::http::{HttpServer, Reply};
use testserver::{HOST, TestCa};
use tresor::{KdfParams, Vault};
use zeroize::Zeroizing;

const TERMIN: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:a@example.org\r\nDTSTART:20261204T090000Z\r\nDTEND:20261204T100000Z\r\nSUMMARY:Abstimmung\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
const KARTE: &str = "BEGIN:VCARD\r\nVERSION:3.0\r\nUID:k1\r\nFN:Bob Beispiel\r\nN:Beispiel;Bob;;;\r\nEMAIL;TYPE=INTERNET:bob@example.org\r\nEND:VCARD\r\n";

fn principal() -> String {
    r#"<d:multistatus xmlns:d="DAV:"><d:response><d:href>/dav/</d:href><d:propstat><d:prop><d:current-user-principal><d:href>/dav/principals/alice/</d:href></d:current-user-principal></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"#.into()
}

fn homes() -> String {
    r#"<d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav" xmlns:a="urn:ietf:params:xml:ns:carddav"><d:response><d:href>/dav/principals/alice/</d:href><d:propstat><d:prop><c:calendar-home-set><d:href>/dav/cal/alice/</d:href></c:calendar-home-set><a:addressbook-home-set><d:href>/dav/card/alice/</d:href></a:addressbook-home-set></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"#.into()
}

fn cal_home() -> String {
    r#"<d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav" xmlns:i="http://apple.com/ns/ical/">
<d:response><d:href>/dav/cal/alice/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
<d:response><d:href>/dav/cal/alice/work/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/><c:calendar/></d:resourcetype><d:displayname>Arbeit</d:displayname><i:calendar-color>#0A64D8FF</i:calendar-color><c:supported-calendar-component-set><c:comp name="VEVENT"/></c:supported-calendar-component-set></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
<d:response><d:href>/dav/cal/alice/tasks/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/><c:calendar/></d:resourcetype><d:displayname>Aufgaben</d:displayname><c:supported-calendar-component-set><c:comp name="VTODO"/></c:supported-calendar-component-set></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
</d:multistatus>"#.into()
}

fn card_home() -> String {
    r#"<d:multistatus xmlns:d="DAV:" xmlns:a="urn:ietf:params:xml:ns:carddav"><d:response><d:href>/dav/card/alice/kontakte/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/><a:addressbook/></d:resourcetype><d:displayname>Kontakte</d:displayname></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"#.into()
}

/// Sammlung mit ctag und Einträgen (Pfad, ETag).
fn listing(coll: &str, ctag: &str, items: &[(&str, &str)]) -> String {
    let mut s = format!(
        r#"<d:multistatus xmlns:d="DAV:" xmlns:cs="http://calendarserver.org/ns/"><d:response><d:href>{coll}</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype><cs:getctag>{ctag}</cs:getctag></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"#
    );
    for (h, e) in items {
        s.push_str(&format!(
            r#"<d:response><d:href>{h}</d:href><d:propstat><d:prop><d:getetag>{e}</d:getetag><d:resourcetype/></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"#
        ));
    }
    s.push_str("</d:multistatus>");
    s
}

fn multiget(ns: &str, prop: &str, items: &[(&str, &str, &str)]) -> String {
    let mut s = format!(r#"<d:multistatus xmlns:d="DAV:" xmlns:x="{ns}">"#);
    for (h, e, data) in items {
        s.push_str(&format!(
            r#"<d:response><d:href>{h}</d:href><d:propstat><d:prop><d:getetag>{e}</d:getetag><x:{prop}><![CDATA[{data}]]></x:{prop}></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"#
        ));
    }
    s.push_str("</d:multistatus>");
    s
}

const CAL: &str = "/dav/cal/alice/work/";
const BOOK: &str = "/dav/card/alice/kontakte/";
const A: &str = "/dav/cal/alice/work/a.ics";

struct Env {
    _tmp: tempfile::TempDir,
    vault: Arc<Vault>,
    db: VaultDb,
    ca: TestCa,
    server: HttpServer,
    password: String,
}

async fn env() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let vault = Arc::new(
        Vault::create(
            &tmp.path().join("t"),
            &testserver::random_secret(),
            KdfParams::RECOMMENDED,
        )
        .unwrap(),
    );
    let ca = TestCa::new("Test-CA DAV");
    let server = HttpServer::start(ca.server_config(&[HOST])).await;
    server.route("PROPFIND", "/dav/", Reply::multistatus(&principal()));
    server.route(
        "PROPFIND",
        "/dav/principals/alice/",
        Reply::multistatus(&homes()),
    );
    server.route(
        "PROPFIND",
        "/dav/cal/alice/",
        Reply::multistatus(&cal_home()),
    );
    server.route(
        "PROPFIND",
        "/dav/card/alice/",
        Reply::multistatus(&card_home()),
    );
    server.route(
        "PROPFIND",
        CAL,
        Reply::multistatus(&listing(CAL, "c1", &[(A, "\"e1\"")])),
    );
    server.route(
        "REPORT",
        CAL,
        Reply::multistatus(&multiget(
            "urn:ietf:params:xml:ns:caldav",
            "calendar-data",
            &[(A, "\"e1\"", TERMIN)],
        )),
    );
    let k = "/dav/card/alice/kontakte/k1.vcf";
    server.route(
        "PROPFIND",
        BOOK,
        Reply::multistatus(&listing(BOOK, "b1", &[(k, "\"k1\"")])),
    );
    server.route(
        "REPORT",
        BOOK,
        Reply::multistatus(&multiget(
            "urn:ietf:params:xml:ns:carddav",
            "address-data",
            &[(k, "\"k1\"", KARTE)],
        )),
    );
    Env {
        db: VaultDb::new(vault.clone()).unwrap(),
        vault,
        ca,
        server,
        password: testserver::random_secret(),
        _tmp: tmp,
    }
}

impl Env {
    fn client_for(&self, base: &str) -> DavClient {
        DavClient::new(
            &Trust::Roots(vec![self.ca.root()]),
            parse_base(base).unwrap(),
            "alice@example.org",
            Zeroizing::new(self.password.clone()),
        )
        .unwrap()
    }
    fn client(&self) -> DavClient {
        self.client_for(&format!("{}/dav/", self.server.base()))
    }
    fn account(&self) -> String {
        let url = format!("{}/dav/", self.server.base());
        self.db
            .run(|c| store::create_account(c, "Kalender", &url, "alice@example.org"))
            .unwrap()
            .id
    }
    async fn synced(&self) -> String {
        let id = self.account();
        dav::sync_account(&self.client(), &self.db, &id)
            .await
            .unwrap();
        id
    }
    fn item_id(&self, href: &str) -> i64 {
        self.db
            .run(|c| {
                Ok(
                    c.query_row("SELECT id FROM dav_items WHERE href = ?1", [href], |r| {
                        r.get(0)
                    })?,
                )
            })
            .unwrap()
    }
    fn item(&self, href: &str) -> store::Item {
        let id = self.item_id(href);
        self.db.run(|c| store::item(c, id)).unwrap()
    }
    fn count(&self, method: &str) -> usize {
        self.server
            .requests()
            .iter()
            .filter(|r| r.method == method)
            .count()
    }
}

#[tokio::test]
async fn suche_und_abgleich() {
    let e = env().await;
    let id = e.synced().await;
    let colls = e.db.run(|c| store::list_collections(c)).unwrap();
    // Reine Aufgabenliste wird nicht übernommen.
    assert_eq!(colls.len(), 2);
    let cal = colls.iter().find(|c| c.kind == "calendar").unwrap();
    assert_eq!(cal.name, "Arbeit");
    assert_eq!(cal.color.as_deref(), Some("#0a64d8"));
    assert_eq!(cal.count, 1);
    // Termin im Zeitraum.
    let ev = e
        .db
        .run(|c| store::events_between(c, 1_796_300_000, 1_796_500_000, &jiff::tz::TimeZone::UTC))
        .unwrap();
    assert_eq!(ev.len(), 1);
    assert_eq!(ev[0].title, "Abstimmung");
    // Kontakte.
    let k = e.db.run(|c| store::contacts(c)).unwrap();
    assert_eq!(k[0].name, "Bob Beispiel");
    assert_eq!(k[0].subtitle, "bob@example.org");
    // Jede Anfrage mit Basic-Auth, nur an die eigene Origin.
    assert!(e.server.requests().iter().all(|r| {
        r.header("authorization")
            .is_some_and(|a| a.starts_with("Basic "))
    }));
    // Unveränderter ctag: kein weiteres Laden.
    let reports = e.count("REPORT");
    dav::sync_account(&e.client(), &e.db, &id).await.unwrap();
    assert_eq!(e.count("REPORT"), reports);
    assert!(
        e.db.run(|c| store::get_account(c, &id))
            .unwrap()
            .last_sync
            .is_some()
    );
}

#[tokio::test]
async fn entfernte_eintraege_verschwinden() {
    let e = env().await;
    let id = e.synced().await;
    e.server.route(
        "PROPFIND",
        CAL,
        Reply::multistatus(&listing(CAL, "c2", &[])),
    );
    let r = dav::sync_account(&e.client(), &e.db, &id).await.unwrap();
    assert_eq!(r.removed, 1);
    assert!(
        e.db.run(|c| store::events_between(c, 0, 400 * 86400 - 1, &jiff::tz::TimeZone::UTC))
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn anlegen_mit_if_none_match() {
    let e = env().await;
    e.synced().await;
    let coll = e.item(A).collection;
    e.server.route(
        "PUT",
        "/dav/cal/alice/work/neu1.ics",
        Reply::status(201).header("ETag", "\"n1\""),
    );
    let input = mailkern::dav::ical::EventInput {
        summary: "Neu".into(),
        location: String::new(),
        description: String::new(),
        timing: mailkern::dav::ical::Timing::Timed {
            start: 1_800_000_000,
            end: 1_800_003_600,
        },
    };
    let data = mailkern::dav::ical::new_event("neu1", &input, 0).unwrap();
    let (id, outcome) = dav::create(&e.client(), &e.db, &coll, "neu1", &data)
        .await
        .unwrap();
    assert_eq!(outcome, Outcome::Sent);
    let put = e
        .server
        .requests()
        .into_iter()
        .find(|r| r.method == "PUT")
        .unwrap();
    assert_eq!(put.header("if-none-match"), Some("*"));
    assert!(
        put.header("content-type")
            .unwrap()
            .starts_with("text/calendar")
    );
    let it = e.db.run(|c| store::item(c, id)).unwrap();
    assert_eq!(it.etag.as_deref(), Some("\"n1\""));
    // Pfad bereits belegt (412): bleibt vorgemerkt, Fehler sichtbar, verwerfbar.
    e.server
        .route("PUT", "/dav/cal/alice/work/neu2.ics", Reply::status(412));
    assert!(matches!(
        dav::create(&e.client(), &e.db, &coll, "neu2", &data).await,
        Err(Error::DavStatus(412))
    ));
    let it = e.item("/dav/cal/alice/work/neu2.ics");
    assert_eq!(it.pending, Some(Pending::Create));
    assert!(it.pending_error.is_some());
    e.db.run(|c| store::discard_pending(c, &it)).unwrap();
    assert!(
        e.db.run(|c| Ok(c.query_row(
            "SELECT count(*) FROM dav_items WHERE href LIKE '%neu2%'",
            [],
            |r| r.get::<_, i64>(0)
        )?))
        .unwrap()
            == 0
    );
}

#[tokio::test]
async fn aendern_mit_if_match_und_konflikt() {
    let e = env().await;
    e.synced().await;
    let mine = TERMIN.replace("Abstimmung", "Meine Fassung");
    // Erfolgreich: If-Match mit bekanntem ETag.
    e.server
        .route("PUT", A, Reply::status(204).header("ETag", "\"e2\""));
    dav::update(&e.client(), &e.db, &e.item(A), &mine)
        .await
        .unwrap();
    let put = e
        .server
        .requests()
        .into_iter()
        .rfind(|r| r.method == "PUT")
        .unwrap();
    assert_eq!(put.header("if-match"), Some("\"e1\""));
    assert_eq!(e.item(A).etag.as_deref(), Some("\"e2\""));

    // Konflikt: Server hat inzwischen geändert.
    let server = TERMIN.replace("Abstimmung", "Serverfassung");
    e.server.route("PUT", A, Reply::status(412));
    e.server.route(
        "GET",
        A,
        Reply::ok("text/calendar", server.clone()).header("ETag", "\"e9\""),
    );
    let mine2 = TERMIN.replace("Abstimmung", "Zweite eigene");
    let r = dav::update(&e.client(), &e.db, &e.item(A), &mine2).await;
    assert!(matches!(r, Err(Error::DavConflict)));
    let it = e.item(A);
    assert_eq!(it.etag.as_deref(), Some("\"e9\""));
    assert!(it.raw.contains("Serverfassung"));
    assert!(
        it.conflict_raw
            .as_deref()
            .unwrap()
            .contains("Zweite eigene")
    );
    // Beide Fassungen sichtbar.
    match dav::view(&it, &jiff::tz::TimeZone::UTC) {
        ItemView::Event { server, mine, .. } => {
            assert_eq!(server.unwrap().summary, "Serverfassung");
            assert_eq!(mine.unwrap().summary, "Zweite eigene");
        }
        _ => panic!(),
    }
    // Ein Abgleich überschreibt die eigene Fassung nicht.
    let ev = e
        .db
        .run(|c| store::events_between(c, 1_796_300_000, 1_796_500_000, &jiff::tz::TimeZone::UTC))
        .unwrap();
    assert!(ev[0].conflict);

    // Eigene Fassung übernehmen: gegen den neuen Serverstand.
    e.server
        .route("PUT", A, Reply::status(204).header("ETag", "\"e10\""));
    dav::resolve(&e.client(), &e.db, &e.item(A), true)
        .await
        .unwrap();
    let put = e
        .server
        .requests()
        .into_iter()
        .rfind(|r| r.method == "PUT")
        .unwrap();
    assert_eq!(put.header("if-match"), Some("\"e9\""));
    let it = e.item(A);
    assert!(it.conflict_raw.is_none());
    assert!(it.raw.contains("Zweite eigene"));
}

#[tokio::test]
async fn konflikt_verwerfen_und_loeschen() {
    let e = env().await;
    e.synced().await;
    e.server.route("PUT", A, Reply::status(412));
    e.server.route(
        "GET",
        A,
        Reply::ok("text/calendar", TERMIN).header("ETag", "\"e1\""),
    );
    let _ = dav::update(
        &e.client(),
        &e.db,
        &e.item(A),
        &TERMIN.replace("Abstimmung", "X"),
    )
    .await;
    dav::resolve(&e.client(), &e.db, &e.item(A), false)
        .await
        .unwrap();
    assert!(e.item(A).conflict_raw.is_none());

    // Löschen mit 412: nichts gelöscht.
    e.server.route("DELETE", A, Reply::status(412));
    assert!(matches!(
        dav::delete(&e.client(), &e.db, &e.item(A)).await,
        Err(Error::DavDeleteConflict)
    ));
    assert!(e.item(A).raw.contains("Abstimmung"));
    // Löschen mit If-Match.
    e.server.route("DELETE", A, Reply::status(204));
    dav::delete(&e.client(), &e.db, &e.item(A)).await.unwrap();
    let del = e
        .server
        .requests()
        .into_iter()
        .rfind(|r| r.method == "DELETE")
        .unwrap();
    assert_eq!(del.header("if-match"), Some("\"e1\""));
    assert!(e.db.run(|c| store::contacts(c)).unwrap().len() == 1);
    assert!(
        e.db.run(|c| Ok(c.query_row(
            "SELECT count(*) FROM dav_items WHERE href = ?1",
            [A],
            |r| r.get::<_, i64>(0)
        )?))
        .unwrap()
            == 0
    );
}

#[tokio::test]
async fn weiterleitung_nur_innerhalb_der_origin() {
    let e = env().await;
    // Gleiche Origin: /.well-known/caldav → /dav/.
    e.server.route("PROPFIND", "/", Reply::status(404));
    e.server.route(
        "PROPFIND",
        "/.well-known/caldav",
        Reply::status(301).header("Location", "/dav/"),
    );
    let base = format!("{}/", e.server.base());
    let found = e.client_for(&base).discover().await.unwrap();
    assert_eq!(found.len(), 2);
    assert!(found.iter().any(|f| f.kind == CollectionKind::Addressbook));

    // Fremde Origin: Abbruch, ohne dass dort eine Anfrage ankommt.
    let fremd = HttpServer::start(e.ca.server_config(&[HOST])).await;
    fremd.route("PROPFIND", "/dav/", Reply::multistatus(&principal()));
    e.server.route(
        "PROPFIND",
        "/.well-known/caldav",
        Reply::status(307).header("Location", &format!("{}/dav/", fremd.base())),
    );
    let r = e.client_for(&base).discover().await;
    assert!(matches!(r, Err(Error::DavRedirect)), "{r:?}");
    assert!(fremd.requests().is_empty());

    // Fremde Pfade in Serverantworten werden ebenso abgewiesen.
    let evil = principal().replace(
        "/dav/principals/alice/",
        &format!("{}/dav/principals/alice/", fremd.base()),
    );
    e.server
        .route("PROPFIND", "/dav/", Reply::multistatus(&evil));
    assert!(matches!(
        e.client().discover().await,
        Err(Error::DavRedirect)
    ));
    assert!(fremd.requests().is_empty());
}

#[tokio::test]
async fn anmeldung_abgelehnt_und_nichts_gefunden() {
    let e = env().await;
    e.server.route("PROPFIND", "/dav/", Reply::status(401));
    assert!(matches!(
        e.client().discover().await,
        Err(Error::LoginRejected)
    ));
    let leer = HttpServer::start(e.ca.server_config(&[HOST])).await;
    let c = DavClient::new(
        &Trust::Roots(vec![e.ca.root()]),
        parse_base(&format!("{}/x/", leer.base())).unwrap(),
        "alice@example.org",
        Zeroizing::new(e.password.clone()),
    )
    .unwrap();
    assert!(matches!(c.discover().await, Err(Error::DavNothingFound)));
    // Fremde CA: Zertifikat abgelehnt.
    let andere = TestCa::new("Andere CA");
    let c = DavClient::new(
        &Trust::Roots(vec![andere.root()]),
        parse_base(&format!("{}/dav/", e.server.base())).unwrap(),
        "alice@example.org",
        Zeroizing::new(e.password.clone()),
    )
    .unwrap();
    let r = c.discover().await;
    assert!(matches!(r, Err(Error::Certificate)), "{r:?}");
}

#[tokio::test]
async fn gesperrt_bricht_ab() {
    let e = env().await;
    let id = e.account();
    e.vault.lock();
    assert!(matches!(
        dav::sync_account(&e.client(), &e.db, &id).await,
        Err(Error::Cancelled)
    ));
}

#[tokio::test]
async fn konto_loeschen_entfernt_alles() {
    let e = env().await;
    let id = e.synced().await;
    e.db.run(|c| store::delete_account(c, &id)).unwrap();
    let n: i64 =
        e.db.run(|c| Ok(c.query_row("SELECT count(*) FROM dav_items", [], |r| r.get(0))?))
            .unwrap();
    assert_eq!(n, 0);
    assert!(e.db.run(|c| store::list_collections(c)).unwrap().is_empty());
}

#[tokio::test]
async fn felder_werden_zusammengefuehrt() {
    let e = env().await;
    e.synced().await;
    // Server hat inzwischen den Ort ergänzt (ETag e5); eigene Änderung: Titel.
    let server = TERMIN.replace(
        "SUMMARY:Abstimmung",
        "SUMMARY:Abstimmung\r\nLOCATION:Raum 7",
    );
    e.server.route("PUT", A, Reply::status(412));
    e.server.route(
        "GET",
        A,
        Reply::ok("text/calendar", server).header("ETag", "\"e5\""),
    );
    e.server.route_if_match(
        "PUT",
        A,
        "\"e5\"",
        Reply::status(204).header("ETag", "\"e6\""),
    );
    let mine = TERMIN.replace("Abstimmung", "Neuer Titel");
    let r = dav::update(&e.client(), &e.db, &e.item(A), &mine)
        .await
        .unwrap();
    assert_eq!(r, Outcome::Merged);
    let it = e.item(A);
    assert!(it.conflict_raw.is_none() && it.pending.is_none());
    assert_eq!(it.etag.as_deref(), Some("\"e6\""));
    let ev = mailkern::dav::ical::event(&it.raw).unwrap();
    assert_eq!(ev.summary, "Neuer Titel");
    assert_eq!(ev.location, "Raum 7");
    // Gesendet wurde die zusammengeführte Fassung gegen den neuen Stand.
    let put = e
        .server
        .requests()
        .into_iter()
        .rfind(|r| r.method == "PUT")
        .unwrap();
    assert_eq!(put.header("if-match"), Some("\"e5\""));
    let body = String::from_utf8(put.body).unwrap();
    assert!(body.contains("Neuer Titel") && body.contains("Raum 7"));
}

#[tokio::test]
async fn warteschlange_ohne_server() {
    let e = env().await;
    let id = e.synced().await;
    // Server vorübergehend nicht verfügbar (503): Änderung bleibt vorgemerkt.
    e.server.route("PUT", A, Reply::status(503));
    let mine = TERMIN.replace("Abstimmung", "Offline geändert");
    let r = dav::update(&e.client(), &e.db, &e.item(A), &mine)
        .await
        .unwrap();
    assert_eq!(r, Outcome::Queued);
    let it = e.item(A);
    assert_eq!(it.pending, Some(Pending::Update));
    assert!(it.raw.contains("Offline geändert"));
    assert!(it.base_raw.as_deref().unwrap().contains("Abstimmung"));
    // Lokal sofort sichtbar, als wartend markiert.
    let ev = e
        .db
        .run(|c| store::events_between(c, 1_796_300_000, 1_796_500_000, &jiff::tz::TimeZone::UTC))
        .unwrap();
    assert_eq!(ev[0].title, "Offline geändert");
    assert!(ev[0].pending);
    // Ein Abgleich ohne Server überschreibt nichts.
    assert!(dav::sync_account(&e.client(), &e.db, &id).await.is_err());
    assert!(e.item(A).raw.contains("Offline geändert"));
    // Löschen offline: verschwindet aus der Ansicht, bleibt vorgemerkt.
    let k = "/dav/card/alice/kontakte/k1.vcf";
    e.server.route("DELETE", k, Reply::status(503));
    assert_eq!(
        dav::delete(&e.client(), &e.db, &e.item(k)).await.unwrap(),
        Outcome::Queued
    );
    assert!(e.db.run(|c| store::contacts(c)).unwrap().is_empty());
    // Server wieder da: der Abgleich sendet die Warteschlange zuerst.
    e.server
        .route("PUT", A, Reply::status(204).header("ETag", "\"e2\""));
    e.server.route("DELETE", k, Reply::status(204));
    e.server.route(
        "PROPFIND",
        CAL,
        Reply::multistatus(&listing(CAL, "c2", &[(A, "\"e2\"")])),
    );
    e.server.route(
        "PROPFIND",
        BOOK,
        Reply::multistatus(&listing(BOOK, "b2", &[])),
    );
    let r = dav::sync_account(&e.client(), &e.db, &id).await.unwrap();
    assert_eq!(r.sent, 2);
    let it = e.item(A);
    assert!(it.pending.is_none() && it.raw.contains("Offline geändert"));
    assert_eq!(e.db.run(|c| store::pending_count(c, &id)).unwrap(), 0);
    let put = e
        .server
        .requests()
        .into_iter()
        .rfind(|r| r.method == "PUT")
        .unwrap();
    assert_eq!(put.header("if-match"), Some("\"e1\""));
}

#[tokio::test]
async fn neu_angelegt_offline_und_verworfen() {
    let e = env().await;
    e.synced().await;
    let coll = e.item(A).collection;
    e.server
        .route("PUT", "/dav/cal/alice/work/off1.ics", Reply::status(503));
    let input = mailkern::dav::ical::EventInput {
        summary: "Offline neu".into(),
        location: String::new(),
        description: String::new(),
        timing: mailkern::dav::ical::Timing::Timed {
            start: 1_796_400_000,
            end: 1_796_403_600,
        },
    };
    let data = mailkern::dav::ical::new_event("off1", &input, 0).unwrap();
    let (id, r) = dav::create(&e.client(), &e.db, &coll, "off1", &data)
        .await
        .unwrap();
    assert_eq!(r, Outcome::Queued);
    // Lokal löschen, bevor gesendet: verschwindet ohne Serveranfrage.
    let deletes = e.count("DELETE");
    let it = e.db.run(|c| store::item(c, id)).unwrap();
    assert_eq!(
        dav::delete(&e.client(), &e.db, &it).await.unwrap(),
        Outcome::Sent
    );
    assert_eq!(e.count("DELETE"), deletes);
    assert!(e.db.run(|c| store::item(c, id)).is_err());
}

#[tokio::test]
async fn auf_dem_server_geloescht_waehrend_lokal_geaendert() {
    let e = env().await;
    e.synced().await;
    e.server.route("PUT", A, Reply::status(412));
    e.server.route("GET", A, Reply::status(404));
    let mine = TERMIN.replace("Abstimmung", "Lokal");
    assert!(matches!(
        dav::update(&e.client(), &e.db, &e.item(A), &mine).await,
        Err(Error::DavConflict)
    ));
    let it = e.item(A);
    assert!(it.server_gone);
    match dav::view(&it, &jiff::tz::TimeZone::UTC) {
        ItemView::Event { server, mine, .. } => {
            assert!(server.is_none());
            assert_eq!(mine.unwrap().summary, "Lokal");
        }
        _ => panic!(),
    }
    // Abgleich entfernt den Konflikt nicht, obwohl der Server ihn nicht mehr kennt.
    e.server.route(
        "PROPFIND",
        CAL,
        Reply::multistatus(&listing(CAL, "c9", &[])),
    );
    let id = e
        .db
        .run(|c| Ok(c.query_row("SELECT id FROM dav_accounts", [], |r| r.get::<_, String>(0))?))
        .unwrap();
    dav::sync_account(&e.client(), &e.db, &id).await.unwrap();
    assert!(e.item(A).server_gone);
    // Eigene Fassung übernehmen: neu anlegen (If-None-Match).
    e.server
        .route("PUT", A, Reply::status(201).header("ETag", "\"n9\""));
    assert_eq!(
        dav::resolve(&e.client(), &e.db, &e.item(A), true)
            .await
            .unwrap(),
        Outcome::Sent
    );
    let put = e
        .server
        .requests()
        .into_iter()
        .rfind(|r| r.method == "PUT")
        .unwrap();
    assert_eq!(put.header("if-none-match"), Some("*"));
    assert!(!e.item(A).server_gone);
}

#[tokio::test]
async fn abgleich_takt() {
    let e = env().await;
    let id = e.account();
    assert_eq!(
        e.db.run(|c| store::get_account(c, &id))
            .unwrap()
            .sync_minutes,
        10
    );
    e.db.run(|c| store::set_sync_minutes(c, &id, 1)).unwrap();
    assert_eq!(
        e.db.run(|c| store::get_account(c, &id))
            .unwrap()
            .sync_minutes,
        1
    );
    for bad in [0, 2, 15, 120] {
        assert!(e.db.run(|c| store::set_sync_minutes(c, &id, bad)).is_err());
    }
}

#[tokio::test]
async fn erinnerungen() {
    let e = env().await;
    e.synced().await;
    let utc = jiff::tz::TimeZone::UTC;
    let start = 1_796_374_800; // 2026-12-04 09:00 UTC (TERMIN)
    let r = |d: Option<u32>| {
        e.db.run(|c| store::reminders(c, start - 7200, start + 7200, d, &utc))
            .unwrap()
    };
    // Ohne eigene Erinnerung und ohne Standard: keine.
    assert!(r(None).is_empty());
    // Standard 15 Minuten.
    let v = r(Some(15));
    assert_eq!(v.len(), 1);
    assert_eq!(v[0].at, start - 900);
    assert_eq!(v[0].calendar, "Arbeit");
    assert_eq!(v[0].title, "Abstimmung");
    // Eigene Erinnerung (10 Minuten) hat Vorrang vor dem Standard.
    let coll = e.item(A).collection;
    let mit = TERMIN.replace(
        "END:VEVENT",
        "BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nEND:VALARM\r\nEND:VEVENT",
    );
    e.db.run(|c| store::upsert_item(c, &coll, A, Some("\"e1\""), &mit))
        .unwrap();
    let v = r(Some(60));
    assert_eq!(v.len(), 1);
    assert_eq!(v[0].at, start - 600);
    // Ausgeblendeter Kalender erinnert nicht.
    e.db.run(|c| store::set_enabled(c, coll.id, false)).unwrap();
    assert!(r(Some(15)).is_empty());
}

// ------------------------------------------- sync-token, RFC 6578 (Etappe 14)

/// Sammlung mit ctag und sync-token.
fn listing_token(coll: &str, ctag: &str, token: &str, items: &[(&str, &str)]) -> String {
    listing(coll, ctag, items).replacen(
        "</cs:getctag>",
        &format!("</cs:getctag><d:sync-token>{token}</d:sync-token>"),
        1,
    )
}

fn sync_antwort(token: &str, changed: &[(&str, &str)], removed: &[&str]) -> String {
    let mut s = String::from(r#"<d:multistatus xmlns:d="DAV:">"#);
    for (h, e) in changed {
        s.push_str(&format!(
            r#"<d:response><d:href>{h}</d:href><d:propstat><d:prop><d:getetag>{e}</d:getetag></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"#
        ));
    }
    for h in removed {
        s.push_str(&format!(
            r#"<d:response><d:href>{h}</d:href><d:status>HTTP/1.1 404 Not Found</d:status></d:response>"#
        ));
    }
    s.push_str(&format!(
        "<d:sync-token>{token}</d:sync-token></d:multistatus>"
    ));
    s
}

fn termin(uid: &str, titel: &str) -> String {
    TERMIN
        .replace("UID:a@example.org", &format!("UID:{uid}"))
        .replace("Abstimmung", titel)
}

fn sync_token(e: &Env) -> Option<String> {
    e.db.run(|c| {
        Ok(c.query_row(
            "SELECT sync_token FROM dav_collections WHERE href = ?1",
            [CAL],
            |r| r.get(0),
        )?)
    })
    .unwrap()
}

#[tokio::test]
async fn sync_token_nur_aenderungen() {
    let e = env().await;
    // Server bietet einen sync-token an: vollständiger Abgleich merkt ihn.
    e.server.route(
        "PROPFIND",
        CAL,
        Reply::multistatus(&listing_token(CAL, "c1", "t1", &[(A, "\"e1\"")])),
    );
    let id = e.synced().await;
    assert_eq!(sync_token(&e).as_deref(), Some("t1"));

    // Änderung: B neu, A gelöscht. Nur der Bericht ab t1 wird gelesen.
    let b = "/dav/cal/alice/work/b.ics";
    e.server.route(
        "PROPFIND",
        CAL,
        Reply::multistatus(&listing_token(CAL, "c2", "t2", &[(b, "\"eb\"")])),
    );
    e.server.route_body(
        "REPORT",
        CAL,
        "sync-collection",
        Reply::multistatus(&sync_antwort("t2", &[(b, "\"eb\"")], &[A])),
    );
    e.server.route(
        "REPORT",
        CAL,
        Reply::multistatus(&multiget(
            "urn:ietf:params:xml:ns:caldav",
            "calendar-data",
            &[(b, "\"eb\"", &termin("b@example.org", "Neu"))],
        )),
    );
    let vorher = e.server.requests().len();
    let r = dav::sync_account(&e.client(), &e.db, &id).await.unwrap();
    assert_eq!((r.changed, r.removed), (1, 1));
    assert_eq!(sync_token(&e).as_deref(), Some("t2"));
    let neu: Vec<_> = e.server.requests().into_iter().skip(vorher).collect();
    assert!(
        neu.iter().any(|q| q.method == "REPORT"
            && String::from_utf8_lossy(&q.body).contains("<d:sync-token>t1</d:sync-token>")),
        "Bericht ab dem bekannten Token"
    );
    assert!(
        !neu.iter()
            .any(|q| q.method == "PROPFIND" && q.header("depth") == Some("1") && q.target == CAL),
        "keine vollständige Liste"
    );
}

#[tokio::test]
async fn ungueltiger_sync_token_vollstaendig() {
    let e = env().await;
    e.server.route(
        "PROPFIND",
        CAL,
        Reply::multistatus(&listing_token(CAL, "c1", "t1", &[(A, "\"e1\"")])),
    );
    let id = e.synced().await;
    // Server verwirft den Token (403 valid-sync-token): vollständiger Abgleich.
    e.server.route(
        "PROPFIND",
        CAL,
        Reply::multistatus(&listing_token(CAL, "c2", "t9", &[(A, "\"e2\"")])),
    );
    e.server
        .route_body("REPORT", CAL, "sync-collection", Reply::status(403));
    e.server.route(
        "REPORT",
        CAL,
        Reply::multistatus(&multiget(
            "urn:ietf:params:xml:ns:caldav",
            "calendar-data",
            &[(A, "\"e2\"", &termin("a@example.org", "Geändert"))],
        )),
    );
    let r = dav::sync_account(&e.client(), &e.db, &id).await.unwrap();
    assert_eq!(
        r.changed, 1,
        "kein Anmeldefehler, sondern vollständiger Abgleich"
    );
    assert_eq!(sync_token(&e).as_deref(), Some("t9"));
}

#[tokio::test]
async fn sync_token_ungueltig_409_vollstaendig() {
    let e = env().await;
    e.server.route(
        "PROPFIND",
        CAL,
        Reply::multistatus(&listing_token(CAL, "c1", "t1", &[(A, "\"e1\"")])),
    );
    let id = e.synced().await;
    e.server.route(
        "PROPFIND",
        CAL,
        Reply::multistatus(&listing_token(CAL, "c2", "t9", &[(A, "\"e2\"")])),
    );
    e.server
        .route_body("REPORT", CAL, "sync-collection", Reply::status(409));
    e.server.route(
        "REPORT",
        CAL,
        Reply::multistatus(&multiget(
            "urn:ietf:params:xml:ns:caldav",
            "calendar-data",
            &[(A, "\"e2\"", &termin("a@example.org", "Geändert"))],
        )),
    );
    let r = dav::sync_account(&e.client(), &e.db, &id).await.unwrap();
    assert_eq!(r.changed, 1, "Rückfall auf den vollständigen Abgleich");
    assert_eq!(sync_token(&e).as_deref(), Some("t9"));
}

#[tokio::test]
async fn kontakt_schluessel_rundlauf() {
    use mailkern::dav::ical::{self, KeyInput};
    use mailkern::openpgp::keystore;
    use sequoia_openpgp::cert::CertBuilder;
    use sequoia_openpgp::parse::Parse;
    use sequoia_openpgp::serialize::SerializeInto;

    let e = env().await;
    let id = e.synced().await;
    let k = "/dav/card/alice/kontakte/k1.vcf";
    // Öffentlicher Schlüssel von Bob im lokalen Schlüsselbund.
    let (bob, _) = CertBuilder::general_purpose(Some("Bob Beispiel <bob@example.org>"))
        .generate()
        .unwrap();
    let fp = bob.fingerprint().to_hex();
    let public = bob
        .clone()
        .strip_secret_key_material()
        .armored()
        .to_vec()
        .unwrap();
    e.db.run(|c| keystore::import(c, &public, None, None))
        .unwrap();

    // Schlüssel aus dem Schlüsselbund in den Kontakt (vCard 3.0) schreiben.
    let item = e.item(k);
    let ContactInputOf(mut input) = ContactInputOf::from(&item.raw);
    input.keys = Some(vec![KeyInput {
        fingerprint: Some(fp.clone()),
        data: Some(
            e.db.run(|c| keystore::export_public_binary(c, &fp))
                .unwrap(),
        ),
        ..Default::default()
    }]);
    let neu = ical::update_contact(&item.raw, &input, 1_796_000_000).unwrap();
    e.server
        .route("PUT", k, Reply::status(204).header("ETag", "\"k2\""));
    dav::update(&e.client(), &e.db, &item, &neu).await.unwrap();
    let put = e
        .server
        .requests()
        .into_iter()
        .rfind(|r| r.method == "PUT")
        .unwrap();
    assert_eq!(put.header("if-match"), Some("\"k1\""));
    let gesendet = String::from_utf8(put.body).unwrap();
    assert!(gesendet.contains("VERSION:3.0"));
    assert!(gesendet.contains("KEY;TYPE=PGP;ENCODING=b:"));
    assert!(!gesendet.contains("PRIVATE"), "nur öffentliche Teile");

    // Server liefert die gespeicherte Karte zurück: nach dem Abgleich ist der
    // Schlüssel mit demselben Fingerabdruck sichtbar.
    e.server.route(
        "PROPFIND",
        BOOK,
        Reply::multistatus(&listing(BOOK, "b2", &[(k, "\"k3\"")])),
    );
    e.server.route(
        "REPORT",
        BOOK,
        Reply::multistatus(&multiget(
            "urn:ietf:params:xml:ns:carddav",
            "address-data",
            &[(k, "\"k3\"", &gesendet)],
        )),
    );
    dav::sync_account(&e.client(), &e.db, &id).await.unwrap();
    let it = e.item(k);
    assert_eq!(it.etag.as_deref(), Some("\"k3\""));
    match dav::view(&it, &jiff::tz::TimeZone::UTC) {
        ItemView::Contact { server, .. } => {
            let keys = server.unwrap().keys;
            assert_eq!(keys.len(), 1);
            assert_eq!(keys[0].fingerprint.as_deref(), Some(fp.as_str()));
            assert!(keys[0].emails.contains(&"bob@example.org".to_owned()));
            assert!(!keys[0].secret);
        }
        _ => panic!(),
    }
    // Übernahme in den Schlüsselbund liefert dieselben Daten.
    let daten = dav::contact_public_key(&it.raw, 0).unwrap();
    assert_eq!(
        sequoia_openpgp::Cert::from_bytes(&daten)
            .unwrap()
            .fingerprint()
            .to_hex(),
        fp
    );
    // Privater Schlüssel in einer Karte wird nicht übernommen.
    let privat = bob.as_tsk().to_vec().unwrap();
    let mit_privat = ical::update_contact(
        &it.raw,
        &mailkern::dav::ical::ContactInput {
            keys: Some(vec![KeyInput {
                fingerprint: Some(fp.clone()),
                data: Some(privat),
                ..Default::default()
            }]),
            ..ContactInputOf::from(&it.raw).0
        },
        1_796_000_100,
    )
    .unwrap();
    assert!(matches!(
        dav::contact_public_key(&mit_privat, 0),
        Err(Error::InvalidInput(_))
    ));
}

/// Eingabe aus einer vorhandenen Karte (unveränderte Felder).
struct ContactInputOf(mailkern::dav::ical::ContactInput);

impl From<&String> for ContactInputOf {
    fn from(raw: &String) -> Self {
        let c = mailkern::dav::ical::contact(raw).unwrap();
        ContactInputOf(mailkern::dav::ical::ContactInput {
            given: c.given,
            family: c.family,
            org: c.org,
            emails: c.emails,
            phones: c.phones,
            note: c.note,
            keys: None,
        })
    }
}

// ---------------------------------------------------------------------------
// Digest-Anmeldung (Issue #96, z. B. all-inkl CalDAV): Basic wird mit 401
// und `WWW-Authenticate: Digest …` abgelehnt.

#[tokio::test]
async fn digest_anmeldung_suche_und_abgleich() {
    let e = env().await;
    e.server.require_digest(testserver::http::Digest::new(
        "alice@example.org",
        &e.password,
    ));
    let client = e.client();
    let id = e.account();
    dav::sync_account(&client, &e.db, &id).await.unwrap();
    let colls = e.db.run(|c| store::list_collections(c)).unwrap();
    assert_eq!(colls.len(), 2);
    let reqs = e.server.requests();
    // Erste Anfrage mit Basic (abgelehnt), danach nur noch Digest.
    assert!(
        reqs[0]
            .header("authorization")
            .is_some_and(|a| a.starts_with("Basic "))
    );
    assert!(reqs[1..].iter().all(|r| {
        r.header("authorization")
            .is_some_and(|a| a.starts_with("Digest "))
    }));
    // Zähler steigt (nc), Passwort steht nie im Klartext in einer Kopfzeile.
    let nc: Vec<&str> = reqs[1..]
        .iter()
        .filter_map(|r| r.header("authorization"))
        .filter_map(|a| a.split(", ").find_map(|p| p.strip_prefix("nc=")))
        .collect();
    assert!(nc.len() >= 3 && nc[0] == "00000001" && nc[1] == "00000002");
    assert!(
        reqs.iter()
            .all(|r| !r.headers.iter().any(|(_, v)| v.contains(&e.password)))
    );
}

#[tokio::test]
async fn digest_abgelaufene_nonce_wird_erneuert() {
    let e = env().await;
    let mut d = testserver::http::Digest::new("alice@example.org", &e.password);
    d.rotate_after = Some(2);
    e.server.require_digest(d);
    let id = e.account();
    dav::sync_account(&e.client(), &e.db, &id).await.unwrap();
    assert_eq!(e.db.run(|c| store::list_collections(c)).unwrap().len(), 2);
}

#[tokio::test]
async fn digest_falsches_passwort_wird_abgelehnt() {
    let e = env().await;
    // Anderes, zur Laufzeit erzeugtes Passwort als das des Clients.
    let anderes = testserver::random_secret();
    assert_ne!(anderes, e.password);
    e.server
        .require_digest(testserver::http::Digest::new("alice@example.org", &anderes));
    assert!(matches!(
        e.client().discover().await,
        Err(Error::LoginRejected)
    ));
    // Höchstens: Basic, Digest – dann Abbruch (keine Schleife).
    assert_eq!(e.server.requests().len(), 2);
}
