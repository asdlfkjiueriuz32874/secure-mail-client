//! Abonnierte Kalender (iCal über HTTPS): Abruf, Wiederholungen, Zeitzonen,
//! ganztägige Termine, vollständiges Ersetzen, Fehlerfälle, nur lesbar.
//! Nur synthetische Daten; Geheimnisse in Adressen werden je Lauf erzeugt.

use std::sync::Arc;

use mailkern::Error;
use mailkern::dav::store;
use mailkern::dav::subscription::{self, MAX_FEED};
use mailkern::store::{Db, VaultDb};
use mailkern::tls::Trust;
use testserver::http::{HttpServer, Reply};
use testserver::{HOST, TestCa};
use tresor::{KdfParams, Vault};

const BERLIN: &str = "BEGIN:VTIMEZONE\r\nTZID:Europe/Berlin\r\nBEGIN:STANDARD\r\nDTSTART:19701025T030000\r\nTZOFFSETFROM:+0200\r\nTZOFFSETTO:+0100\r\nRRULE:FREQ=YEARLY;BYMONTH=10;BYDAY=-1SU\r\nEND:STANDARD\r\nBEGIN:DAYLIGHT\r\nDTSTART:19700329T020000\r\nTZOFFSETFROM:+0100\r\nTZOFFSETTO:+0200\r\nRRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=-1SU\r\nEND:DAYLIGHT\r\nEND:VTIMEZONE\r\n";
const UNUSED_ZONE: &str = "BEGIN:VTIMEZONE\r\nTZID:Asia/Tokyo\r\nBEGIN:STANDARD\r\nDTSTART:19700101T000000\r\nTZOFFSETFROM:+0900\r\nTZOFFSETTO:+0900\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\n";

fn feed(events: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Beispiel//Intern//DE\r\nX-WR-CALNAME:Intern\r\n{BERLIN}{UNUSED_ZONE}{events}END:VCALENDAR\r\n"
    )
}

/// Wöchentlicher Termin (Mo, 6×) mit Ausnahme und verschobenem Termin,
/// ganztägiger Termin über zwei Tage, Termin mit fremder Erinnerung.
fn events_v1() -> String {
    [
        "BEGIN:VEVENT\r\nUID:jour-fixe@example.org\r\nDTSTART;TZID=Europe/Berlin:20261207T090000\r\nDTEND;TZID=Europe/Berlin:20261207T093000\r\nRRULE:FREQ=WEEKLY;BYDAY=MO;COUNT=6\r\nEXDATE;TZID=Europe/Berlin:20261221T090000\r\nSUMMARY:Jour fixe\r\nEND:VEVENT\r\n",
        "BEGIN:VEVENT\r\nUID:jour-fixe@example.org\r\nRECURRENCE-ID;TZID=Europe/Berlin:20261214T090000\r\nDTSTART;TZID=Europe/Berlin:20261214T110000\r\nDTEND;TZID=Europe/Berlin:20261214T113000\r\nSUMMARY:Jour fixe (verschoben)\r\nEND:VEVENT\r\n",
        "BEGIN:VEVENT\r\nUID:jour-fixe@example.org\r\nRECURRENCE-ID;TZID=Europe/Berlin:20261228T090000\r\nDTSTART;TZID=Europe/Berlin:20261228T090000\r\nDTEND;TZID=Europe/Berlin:20261228T093000\r\nSTATUS:CANCELLED\r\nSUMMARY:Jour fixe\r\nEND:VEVENT\r\n",
        "BEGIN:VEVENT\r\nUID:betriebsferien@example.org\r\nDTSTART;VALUE=DATE:20261224\r\nDTEND;VALUE=DATE:20261226\r\nSUMMARY:Betriebsferien\r\nEND:VEVENT\r\n",
        "BEGIN:VEVENT\r\nUID:feier@example.org\r\nDTSTART:20261218T160000Z\r\nDTEND:20261218T190000Z\r\nSUMMARY:Weihnachtsfeier\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT15M\r\nDESCRIPTION:fremd\r\nEND:VALARM\r\nEND:VEVENT\r\n",
    ]
    .concat()
}

struct Env {
    _tmp: tempfile::TempDir,
    _vault: Arc<Vault>,
    db: VaultDb,
    trust: Trust,
    server: HttpServer,
    /// Geheimnis im Pfad wie bei privaten Kalender-Links.
    secret: String,
}

impl Env {
    fn url(&self) -> String {
        format!("{}/ical/{}/intern.ics", self.server.base(), self.secret)
    }
    fn path(&self) -> String {
        format!("/ical/{}/intern.ics", self.secret)
    }
    fn serve(&self, body: &str) {
        self.server.route(
            "GET",
            &self.path(),
            Reply::ok("text/calendar; charset=utf-8", body.as_bytes().to_vec()),
        );
    }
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
    let ca = TestCa::new("Test-CA Abo");
    let server = HttpServer::start(ca.server_config(&[HOST])).await;
    let db = VaultDb::new(vault.clone()).unwrap();
    Env {
        _tmp: tmp,
        _vault: vault,
        db,
        trust: Trust::Roots(vec![ca.root()]),
        server,
        secret: testserver::random_secret(),
    }
}

async fn subscribe(e: &Env) -> mailkern::Result<(store::DavAccount, usize)> {
    let url = subscription::normalize_url(&e.url())?;
    let data = subscription::fetch(&e.trust, &url).await?;
    let feed = subscription::split_feed(&data)?;
    e.db.run(|c| subscription::store_new(c, "Intern", &url, 60, &feed, 1))
}

fn titles(e: &Env, from: i64, to: i64) -> Vec<(i64, String)> {
    e.db.run(|c| store::events_between(c, from, to, &jiff::tz::TimeZone::UTC))
        .unwrap()
        .into_iter()
        .map(|o| (o.start, o.title))
        .collect()
}

// 2026-12-01 00:00 UTC bis 2027-01-31
const FROM: i64 = 1_796_083_200;
const TO: i64 = 1_801_353_600;

#[tokio::test]
async fn abo_mit_wiederholung_zeitzone_und_ganztaegig() {
    let e = env().await;
    e.serve(&feed(&events_v1()));
    let (acc, n) = subscribe(&e).await.expect("abonnieren");
    assert!(acc.subscription);
    assert_eq!(acc.sync_minutes, 60);
    assert_eq!(n, 3);
    let reqs = e.server.requests();
    assert_eq!(reqs.len(), 1);
    assert!(reqs[0].header("authorization").is_none());
    assert!(reqs[0].header("cookie").is_none());

    let t = titles(&e, FROM, TO);
    let jour: Vec<_> = t
        .iter()
        .filter(|(_, s)| s.starts_with("Jour fixe"))
        .collect();
    // 6 Termine, einer entfällt (EXDATE), einer ist abgesagt (CANCELLED),
    // einer ist verschoben.
    assert_eq!(jour.len(), 4, "{t:?}");
    // 28.12. abgesagt.
    assert!(!jour.iter().any(|(s, _)| *s == 1_798_416_000 + 8 * 3600));
    // 7.12. 09:00 Berlin = 08:00 UTC
    assert!(jour.iter().any(|(s, _)| *s == 1_796_601_600 + 8 * 3600));
    // Verschoben: 14.12. 11:00 Berlin = 10:00 UTC, nicht mehr 08:00.
    assert!(
        jour.iter()
            .any(|(s, n)| *s == 1_797_206_400 + 10 * 3600 && n == "Jour fixe (verschoben)")
    );
    assert!(!jour.iter().any(|(s, _)| *s == 1_797_206_400 + 8 * 3600));
    // EXDATE 21.12. fehlt.
    assert!(!jour.iter().any(|(s, _)| *s == 1_797_811_200 + 8 * 3600));

    // Ganztägig über zwei Tage.
    let occ =
        e.db.run(|c| store::events_between(c, FROM, TO, &jiff::tz::TimeZone::UTC))
            .unwrap();
    let ferien = occ.iter().find(|o| o.title == "Betriebsferien").unwrap();
    assert!(ferien.all_day);
    assert_eq!(ferien.end - ferien.start, 2 * 86400);

    // Fremde Erinnerung und ungenutzte Zeitzone nicht übernommen.
    let raws: Vec<String> =
        e.db.run(|c| {
            let coll = store::collections_of(c, &acc.id)?.remove(0);
            let mut st = c
                .prepare("SELECT raw FROM dav_items WHERE collection_id = ?1")
                .unwrap();
            Ok(st
                .query_map([coll.id], |r| r.get(0))
                .unwrap()
                .collect::<Result<Vec<String>, _>>()
                .unwrap())
        })
        .unwrap();
    assert!(raws.iter().all(|r| !r.contains("VALARM")));
    assert!(raws.iter().all(|r| !r.contains("Asia/Tokyo")));
    assert!(raws.iter().any(|r| r.contains("TZID:Europe/Berlin")));
}

#[tokio::test]
async fn aktualisieren_ersetzt_vollstaendig() {
    let e = env().await;
    e.serve(&feed(&events_v1()));
    let (acc, _) = subscribe(&e).await.unwrap();
    // Neue Fassung: Feier entfällt, Ferien umbenannt, neuer Termin.
    let v2 = events_v1()
        .replace(
            "SUMMARY:Betriebsferien",
            "SUMMARY:Betriebsferien (geändert)",
        )
        .split("BEGIN:VEVENT\r\nUID:feier@example.org")
        .next()
        .unwrap()
        .to_owned()
        + "BEGIN:VEVENT\r\nUID:neu@example.org\r\nDTSTART:20270105T080000Z\r\nDTEND:20270105T090000Z\r\nSUMMARY:Neujahrsempfang\r\nEND:VEVENT\r\n";
    e.serve(&feed(&v2));
    let r = subscription::refresh(&e.trust, &e.db, &acc.id)
        .await
        .unwrap();
    assert_eq!((r.events, r.removed), (3, 1));
    let t: Vec<String> = titles(&e, FROM, TO).into_iter().map(|(_, s)| s).collect();
    assert!(t.contains(&"Betriebsferien (geändert)".to_owned()));
    assert!(t.contains(&"Neujahrsempfang".to_owned()));
    assert!(!t.contains(&"Weihnachtsfeier".to_owned()));
    let acc2 = e.db.run(|c| store::get_account(c, &acc.id)).unwrap();
    assert!(acc2.last_sync.unwrap() > 1);
}

#[tokio::test]
async fn fehlerhafte_datei_laesst_bisherigen_stand_stehen() {
    let e = env().await;
    e.serve(&feed(&events_v1()));
    let (acc, _) = subscribe(&e).await.unwrap();
    let before = titles(&e, FROM, TO);
    for bad in [
        Reply::ok("text/html", b"<html>Anmeldung</html>".to_vec()),
        Reply::status(500),
        Reply::status(404),
    ] {
        e.server.route("GET", &e.path(), bad);
        let err = subscription::refresh(&e.trust, &e.db, &acc.id)
            .await
            .unwrap_err();
        // Die Adresse (mit Geheimnis) erscheint nicht in der Meldung.
        assert!(!err.to_string().contains(&e.secret), "{err}");
        assert_eq!(titles(&e, FROM, TO), before);
    }
}

#[tokio::test]
async fn abo_ist_nur_lesbar() {
    let e = env().await;
    e.serve(&feed(&events_v1()));
    let (acc, _) = subscribe(&e).await.unwrap();
    e.db.run(|c| {
        let coll = store::collections_of(c, &acc.id)?.remove(0);
        assert!(coll.subscription);
        let id: i64 = c
            .query_row(
                "SELECT id FROM dav_items WHERE collection_id = ?1 LIMIT 1",
                [coll.id],
                |r| r.get(0),
            )
            .unwrap();
        let item = store::item(c, id)?;
        let raw = item.raw.clone();
        assert!(matches!(
            store::local_create(c, &coll, "x.ics", &raw),
            Err(Error::InvalidInput(_))
        ));
        assert!(matches!(
            store::local_store_new(c, &coll, "x", &raw),
            Err(Error::InvalidInput(_))
        ));
        assert!(matches!(
            store::local_update(c, &item, &raw),
            Err(Error::InvalidInput(_))
        ));
        assert!(matches!(
            store::local_delete(c, &item),
            Err(Error::InvalidInput(_))
        ));
        assert!(matches!(
            store::local_store_delete(c, &item),
            Err(Error::InvalidInput(_))
        ));
        // Takt: nur die Abo-Werte.
        assert!(store::set_sync_minutes(c, &acc.id, 15).is_ok());
        assert!(store::set_sync_minutes(c, &acc.id, 1).is_err());
        let view = store::list_collections(c)?;
        assert!(view.iter().any(|v| v.id == coll.id && v.readonly));
        Ok(())
    })
    .unwrap();
}

#[tokio::test]
async fn doppelt_abonnieren_abgelehnt() {
    let e = env().await;
    e.serve(&feed(&events_v1()));
    subscribe(&e).await.unwrap();
    assert!(matches!(subscribe(&e).await, Err(Error::InvalidInput(_))));
    let n = e.db.run(|c| store::list_accounts(c)).unwrap().len();
    assert_eq!(n, 1);
}

#[tokio::test]
async fn grenzen_und_unsichere_adressen() {
    let e = env().await;
    // Zu groß (Content-Length).
    e.server.route(
        "GET",
        &e.path(),
        Reply::ok("text/calendar", vec![b'x'; MAX_FEED + 1]),
    );
    let url = subscription::normalize_url(&e.url()).unwrap();
    assert!(subscription::fetch(&e.trust, &url).await.is_err());
    // Zu viele Termine.
    let many: String = (0..5001)
        .map(|i| format!("BEGIN:VEVENT\r\nUID:{i}@example.org\r\nDTSTART:20261201T080000Z\r\nSUMMARY:T{i}\r\nEND:VEVENT\r\n"))
        .collect();
    assert!(matches!(
        subscription::split_feed(feed(&many).as_bytes()),
        Err(Error::InvalidInput(_))
    ));
    // Keine Kalenderdatei.
    assert!(subscription::split_feed(b"<html></html>").is_err());
    // Weiterleitung auf http: abgebrochen.
    e.server.route(
        "GET",
        &e.path(),
        Reply::status(302).header("Location", "http://localhost:1/intern.ics"),
    );
    assert!(subscription::fetch(&e.trust, &url).await.is_err());
    // http:// wird nicht angenommen.
    assert!(subscription::normalize_url("http://cal.example.org/a.ics").is_err());
    // Fremde CA: Abbruch.
    let other = Trust::Roots(vec![TestCa::new("Andere").root()]);
    e.serve(&feed(&events_v1()));
    assert!(matches!(
        subscription::fetch(&other, &url).await,
        Err(Error::Certificate)
    ));
    // Kein Abo bei Fehlern angelegt.
    assert!(e.db.run(|c| store::list_accounts(c)).unwrap().is_empty());
}
