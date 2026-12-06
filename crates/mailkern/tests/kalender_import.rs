//! Etappe 10: Kalender und Adressbuch nur auf diesem Gerät, Dubletten bei
//! Kontakten, ICS-Import und Antworten auf Einladungen (iTIP).
//! Nur synthetische Daten (example.org).

use std::sync::Arc;

use jiff::tz::TimeZone;
use mailkern::Error;
use mailkern::account::{self, NewAccount, Security, Server};
use mailkern::dav::client::CollectionKind;
use mailkern::dav::ical;
use mailkern::dav::invite::{self, Response};
use mailkern::dav::{self, Outcome, store};
use mailkern::send::{self, CalendarPart, Draft};
use mailkern::store::{Db, VaultDb};
use tresor::{KdfParams, Vault};

fn db() -> (tempfile::TempDir, VaultDb) {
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
    (tmp, db)
}

fn utc() -> TimeZone {
    TimeZone::UTC
}

const EINLADUNG: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Beispiel//DE\r\nMETHOD:REQUEST\r\n\
BEGIN:VTIMEZONE\r\nTZID:Europe/Berlin\r\nBEGIN:STANDARD\r\nDTSTART:19701025T030000\r\nTZOFFSETFROM:+0200\r\nTZOFFSETTO:+0100\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\n\
BEGIN:VEVENT\r\nUID:planung-1@example.org\r\nSEQUENCE:2\r\nDTSTAMP:20261201T080000Z\r\n\
DTSTART;TZID=Europe/Berlin:20261210T100000\r\nDTEND;TZID=Europe/Berlin:20261210T110000\r\n\
SUMMARY:Planung\r\nLOCATION:Raum 3\r\n\
ORGANIZER;CN=Bob Beispiel:mailto:bob@example.org\r\n\
ATTENDEE;CN=Alice;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:Alice@Example.org\r\n\
ATTENDEE;CN=Carol;PARTSTAT=ACCEPTED:mailto:carol@example.org\r\n\
BEGIN:VALARM\r\nACTION:EMAIL\r\nTRIGGER:-PT5M\r\nEND:VALARM\r\n\
END:VEVENT\r\nEND:VCALENDAR\r\n";

const ZWEI: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nMETHOD:PUBLISH\r\n\
BEGIN:VEVENT\r\nUID:a@example.org\r\nDTSTART:20261204T090000Z\r\nDTEND:20261204T100000Z\r\nSUMMARY:Erster\r\nRRULE:FREQ=WEEKLY;COUNT=3\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:b@example.org\r\nDTSTART;VALUE=DATE:20261224\r\nSUMMARY:Zweiter\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:a@example.org\r\nRECURRENCE-ID:20261211T090000Z\r\nDTSTART:20261211T120000Z\r\nDTEND:20261211T130000Z\r\nSUMMARY:Erster verschoben\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:c@example.org\r\nSUMMARY:Ohne Beginn\r\nEND:VEVENT\r\n\
END:VCALENDAR\r\n";

// ---------------------------------------------------------------- ICS lesen

#[test]
fn mehrere_termine_getrennt_nach_uid() {
    let c = invite::parse_ics(ZWEI.as_bytes(), &utc()).unwrap();
    assert_eq!(c.method.as_deref(), Some("PUBLISH"));
    assert_eq!(c.events.len(), 2, "Ausnahme bleibt beim Haupttermin");
    assert_eq!(c.skipped, 1, "Termin ohne Beginn übersprungen");
    let a = &c.events[0];
    assert_eq!(
        (a.index, a.uid.as_str(), a.summary.as_str()),
        (0, "a@example.org", "Erster")
    );
    assert!(a.recurring);
    let b = &c.events[1];
    assert!(b.all_day);
    assert_eq!(b.start_date.as_deref(), Some("2026-12-24"));
    assert_eq!(b.end_date.as_deref(), Some("2026-12-25"));
    // Objekt enthält beide VEVENTs von a, kein METHOD.
    let obj = c.object(0).unwrap();
    assert_eq!(obj.matches("BEGIN:VEVENT").count(), 2);
    assert!(!obj.contains("METHOD"));
    assert!(c.object(2).is_none());
}

#[test]
fn einladung_mit_teilnehmern_ohne_fremde_alarme() {
    let c = invite::parse_ics(EINLADUNG.as_bytes(), &utc()).unwrap();
    assert_eq!(c.method.as_deref(), Some("REQUEST"));
    let e = &c.events[0];
    assert_eq!(e.summary, "Planung");
    assert_eq!(e.location, "Raum 3");
    // 10:00 Berlin = 09:00 UTC
    assert_eq!(e.start, 1_796_893_200);
    assert_eq!(e.end - e.start, 3600);
    let o = e.organizer.as_ref().unwrap();
    assert_eq!(
        (o.email.as_str(), o.name.as_str()),
        ("bob@example.org", "Bob Beispiel")
    );
    assert_eq!(e.attendees.len(), 2);
    assert_eq!(
        e.attendees[0].email, "alice@example.org",
        "klein geschrieben, ohne mailto:"
    );
    assert_eq!(e.attendees[0].status, "needs-action");
    assert_eq!(e.attendees[1].status, "accepted");
    let obj = c.object(0).unwrap();
    assert!(
        !obj.contains("VALARM"),
        "fremde Erinnerungen werden nicht übernommen"
    );
    assert!(obj.contains("BEGIN:VTIMEZONE"));
}

#[test]
fn ungueltige_dateien_klar_abgelehnt() {
    let msg = |d: &[u8]| match invite::parse_ics(d, &utc()) {
        Err(Error::InvalidInput(m)) => m,
        other => panic!("erwartet Ablehnung, erhalten {other:?}"),
    };
    assert!(msg(b"\xff\xfe\x00kaputt").contains("UTF-8"));
    assert!(msg(b"BEGIN:VCARD\r\nFN:x\r\nEND:VCARD\r\n").contains("keine Kalenderdatei"));
    assert!(msg(b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nEND:VCALENDAR\r\n").contains("keine Termine"));
    assert!(
        msg(b"BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:x\r\nSUMMARY:ohne Zeit\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n")
            .contains("keine lesbaren")
    );
    assert!(msg(&vec![b'a'; invite::MAX_ICS + 1]).contains("zu groß"));
    let mut viele = String::from("BEGIN:VCALENDAR\r\n");
    for i in 0..=invite::MAX_EVENTS {
        viele.push_str(&format!(
            "BEGIN:VEVENT\r\nUID:{i}@example.org\r\nDTSTART:20261204T090000Z\r\nEND:VEVENT\r\n"
        ));
    }
    viele.push_str("END:VCALENDAR\r\n");
    assert!(msg(viele.as_bytes()).contains("zu viele Termine"));
    // Mit BOM und ohne UID: wird gelesen, UID vergeben.
    let ohne_uid = "\u{feff}BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nDTSTART:20261204T090000Z\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let c = invite::parse_ics(ohne_uid.as_bytes(), &utc()).unwrap();
    assert!(c.events[0].uid.ends_with("@secure-mail-client"));
}

#[test]
fn robust_gegen_zufaellige_eingaben() {
    // Begrenzte Zufallseingaben: kein Absturz, nur Ergebnis oder Fehler.
    let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
    let teile = [
        "BEGIN:VCALENDAR\r\n",
        "BEGIN:VEVENT\r\n",
        "END:VEVENT\r\n",
        "END:VCALENDAR\r\n",
        "UID:x\r\n",
        "DTSTART:20261204T090000Z\r\n",
        "DTSTART;TZID=\"a:b\":2026\r\n",
        "ATTENDEE;CN=\"x\":mailto:a@example.org\r\n",
        "BEGIN:VALARM\r\n",
        "END:VALARM\r\n",
        " fortsetzung\r\n",
        "RRULE:FREQ=DAILY\r\n",
        "\u{202e}\r\n",
        ";;;:\r\n",
    ];
    for _ in 0..2000 {
        let mut s = String::new();
        for _ in 0..(seed % 24) {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            s.push_str(teile[(seed % teile.len() as u64) as usize]);
        }
        let _ = invite::parse_ics(s.as_bytes(), &utc());
    }
}

// ------------------------------------------------------- Einladungen (iTIP)

#[test]
fn antwort_nur_mit_eigenem_teilnehmer() {
    let c = invite::parse_ics(EINLADUNG.as_bytes(), &utc()).unwrap();
    let e = &c.events[0];
    let own = ["alice@example.org".to_owned()];
    assert_eq!(invite::invited_as(&c, e, &own), Some("alice@example.org"));
    assert_eq!(
        invite::invited_as(&c, e, &["dave@example.org".to_owned()]),
        None
    );

    let r = invite::reply(
        c.object(0).unwrap(),
        "alice@example.org",
        Response::Accepted,
        1_796_000_000,
    )
    .unwrap();
    assert!(r.contains("METHOD:REPLY"));
    assert!(r.contains("UID:planung-1@example.org"));
    assert!(r.contains("SEQUENCE:2"));
    assert!(r.contains("ORGANIZER;CN=Bob Beispiel:mailto:bob@example.org"));
    assert!(r.contains("PARTSTAT=ACCEPTED"));
    assert!(!r.contains("RSVP"));
    assert!(
        !r.contains("carol@example.org"),
        "nur der eigene Teilnehmer"
    );
    assert!(!r.contains("LOCATION"));
    // Wer nicht eingeladen ist, kann nicht antworten.
    assert!(matches!(
        invite::reply(
            c.object(0).unwrap(),
            "dave@example.org",
            Response::Declined,
            0
        ),
        Err(Error::InvalidInput(_))
    ));

    // Gespeicherte Fassung trägt den eigenen Status.
    let s = invite::with_partstat(
        c.object(0).unwrap(),
        "alice@example.org",
        Response::Tentative,
    )
    .unwrap();
    assert!(s.contains("PARTSTAT=TENTATIVE"));
    assert!(s.contains("carol@example.org;") || s.contains("PARTSTAT=ACCEPTED"));
    assert!(!Response::Declined.stores());
    assert!(Response::Accepted.stores());
}

#[test]
fn veroeffentlichung_ist_keine_einladung() {
    let c = invite::parse_ics(ZWEI.as_bytes(), &utc()).unwrap();
    assert_eq!(
        invite::invited_as(&c, &c.events[0], &["a@example.org".into()]),
        None
    );
}

#[test]
fn antwortnachricht_mit_kalenderteil() {
    let (_t, db) = db();
    let acc = konto(&db);
    let o = send::build(
        &acc,
        Draft {
            to: vec!["bob@example.org".into()],
            subject: "Zugesagt: Planung".into(),
            body: "Alice hat zugesagt.".into(),
            calendar: Some(CalendarPart {
                method: "REPLY",
                data: "BEGIN:VCALENDAR\r\nMETHOD:REPLY\r\nEND:VCALENDAR\r\n".into(),
            }),
            ..Default::default()
        },
    )
    .unwrap();
    let raw = String::from_utf8(o.raw).unwrap();
    assert!(raw.contains("multipart/alternative"));
    assert!(raw.contains("text/calendar; charset=utf-8; method=REPLY"));
    assert!(raw.contains("Alice hat zugesagt."));
    // Empfangsseite: Kalenderteil erscheint als Anhang und ist abrufbar.
    let v = mailkern::mime::view(raw.as_bytes()).unwrap();
    let a = v
        .attachments
        .iter()
        .find(|a| a.mime == "text/calendar")
        .expect("Kalenderteil als Anhang");
    let data = mailkern::mime::attachment(raw.as_bytes(), a.index).unwrap();
    assert!(String::from_utf8_lossy(&data.data).contains("METHOD:REPLY"));
}

fn konto(db: &VaultDb) -> account::Account {
    let s = |h: &str| Server {
        host: h.into(),
        port: 993,
        security: Security::Tls,
    };
    db.run(|c| {
        account::create(
            c,
            NewAccount {
                name: "Alice".into(),
                email: "alice@example.org".into(),
                username: "alice".into(),
                imap: s("imap.example.org"),
                smtp: s("smtp.example.org"),
            },
        )
    })
    .unwrap()
}

// ------------------------------------------------- Nur auf diesem Gerät

fn lokale(db: &VaultDb) -> (store::Collection, store::Collection) {
    db.run(|c| store::set_local(c, true)).unwrap();
    let all = db.run(|c| store::list_collections(c)).unwrap();
    let id = |k: &str| all.iter().find(|x| x.local && x.kind == k).unwrap().id;
    (
        db.run(|c| store::collection(c, id("calendar"))).unwrap(),
        db.run(|c| store::collection(c, id("addressbook"))).unwrap(),
    )
}

#[test]
fn lokaler_kalender_und_adressbuch() {
    let (_t, db) = db();
    assert!(!db.run(|c| store::local_active(c)).unwrap());
    let (cal, book) = lokale(&db);
    assert!(cal.local && book.local);
    assert_eq!(cal.kind, CollectionKind::Calendar);
    // Kein DAV-Konto mit Server: wird nie abgeglichen.
    assert!(db.run(|c| store::list_accounts(c)).unwrap().is_empty());

    // Anlegen, ändern, löschen: sofort gültig, nichts vorgemerkt.
    let ev = ical::new_event(
        "u1@secure-mail-client",
        &ical::EventInput {
            summary: "Zahnarzt".into(),
            location: String::new(),
            description: String::new(),
            timing: ical::Timing::Timed {
                start: 1_796_896_800,
                end: 1_796_900_400,
            },
        },
        0,
    )
    .unwrap();
    let (id, o) = dav::create_local(&db, &cal, "u1", &ev).unwrap();
    assert_eq!(o, Outcome::Saved);
    let item = db.run(|c| store::item(c, id)).unwrap();
    assert!(item.pending.is_none());
    assert!(item.href.starts_with(store::LOCAL_CALENDAR_HREF));
    let evs = db
        .run(|c| store::events_between(c, 1_796_800_000, 1_797_000_000, &utc()))
        .unwrap();
    assert_eq!(evs.len(), 1);
    let neu = ev.replace("Zahnarzt", "Zahnarzt neu");
    assert_eq!(dav::update_local(&db, &item, &neu).unwrap(), Outcome::Saved);
    assert!(
        db.run(|c| store::item(c, id))
            .unwrap()
            .raw
            .contains("Zahnarzt neu")
    );

    // Ausschalten blendet aus, Daten bleiben; Einschalten zeigt sie wieder.
    db.run(|c| store::set_local(c, false)).unwrap();
    assert!(db.run(|c| store::list_collections(c)).unwrap().is_empty());
    assert!(
        db.run(|c| store::events_between(c, 1_796_800_000, 1_797_000_000, &utc()))
            .unwrap()
            .is_empty()
    );
    db.run(|c| store::set_local(c, true)).unwrap();
    assert_eq!(
        db.run(|c| store::list_collections(c)).unwrap().len(),
        2,
        "keine zweite Anlage"
    );
    let item = db.run(|c| store::item(c, id)).unwrap();
    assert_eq!(dav::delete_local(&db, &item).unwrap(), Outcome::Saved);
    assert!(matches!(
        db.run(|c| store::item(c, id)),
        Err(Error::NotFound)
    ));
}

#[test]
fn server_sammlung_nicht_lokal_beschreibbar() {
    let (_t, db) = db();
    let acc = db
        .run(|c| store::create_account(c, "Server", "https://dav.example.org/", "alice"))
        .unwrap();
    db.run(|c| {
        c.execute(
            "INSERT INTO dav_collections (account_id, kind, href, name) VALUES (?1, 'calendar', '/c/', 'C')",
            [&acc.id],
        )
        .map_err(Error::from)
    })
    .unwrap();
    let id = db.run(|c| store::list_collections(c)).unwrap()[0].id;
    let coll = db.run(|c| store::collection(c, id)).unwrap();
    assert!(!coll.local);
    assert!(matches!(
        dav::create_local(&db, &coll, "x", "BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n"),
        Err(Error::InvalidInput(_))
    ));
}

fn kontakt(given: &str, email: &str) -> String {
    ical::new_contact(
        &dav::new_uid(),
        &ical::ContactInput {
            given: given.into(),
            family: "Beispiel".into(),
            org: String::new(),
            emails: vec![ical::Entry {
                kind: ical::Kind::Work,
                value: email.into(),
            }],
            phones: vec![],
            note: String::new(),
            keys: None,
        },
        0,
    )
    .unwrap()
}

#[test]
fn dubletten_nach_email() {
    let (_t, db) = db();
    let (_, book) = lokale(&db);
    let (bob, _) = dav::create_local(&db, &book, "k1", &kontakt("Bob", "Bob@Example.org")).unwrap();
    dav::create_local(&db, &book, "k2", &kontakt("Bobby", "bob@example.org.test")).unwrap();

    let m = db
        .run(|c| store::contacts_with_email(c, " mailto:BOB@example.org "))
        .unwrap();
    assert_eq!(m.len(), 1, "genaue Adresse, keine Teilübereinstimmung");
    assert_eq!(m[0].id, bob);
    assert_eq!(m[0].name, "Bob Beispiel");
    assert!(
        db.run(|c| store::contacts_with_email(c, "carol@example.org"))
            .unwrap()
            .is_empty()
    );
    assert!(matches!(
        db.run(|c| store::contacts_with_email(c, "kein-at")),
        Err(Error::InvalidInput(_))
    ));
    // Gelöschte zählen nicht.
    let item = db.run(|c| store::item(c, bob)).unwrap();
    dav::delete_local(&db, &item).unwrap();
    assert!(
        db.run(|c| store::contacts_with_email(c, "bob@example.org"))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn termin_per_uid_wiedererkannt() {
    let (_t, db) = db();
    let (cal, _) = lokale(&db);
    let c = invite::parse_ics(EINLADUNG.as_bytes(), &utc()).unwrap();
    assert!(
        db.run(|x| store::events_with_uid(x, "planung-1@example.org"))
            .unwrap()
            .is_empty()
    );
    dav::create_local(&db, &cal, "h1", c.object(0).unwrap()).unwrap();
    let m = db
        .run(|x| store::events_with_uid(x, "planung-1@example.org"))
        .unwrap();
    assert_eq!(m.len(), 1);
    assert_eq!(m[0].collection_id, cal.id);
    assert!(
        db.run(|x| store::events_with_uid(x, "planung-1"))
            .unwrap()
            .is_empty(),
        "genaue UID"
    );
}

#[test]
fn kalender_fuer_einladungen_je_konto() {
    let (_t, db) = db();
    let acc = konto(&db);
    let (cal, book) = lokale(&db);
    assert_eq!(
        db.run(|c| store::invite_calendar(c, &acc.id)).unwrap(),
        None
    );
    db.run(|c| store::set_invite_calendar(c, &acc.id, Some(cal.id)))
        .unwrap();
    assert_eq!(
        db.run(|c| store::invite_calendar(c, &acc.id)).unwrap(),
        Some(cal.id)
    );
    // Kein Kalender oder fremdes Konto: abgelehnt.
    assert!(
        db.run(|c| store::set_invite_calendar(c, &acc.id, Some(book.id)))
            .is_err()
    );
    assert!(
        db.run(|c| store::set_invite_calendar(c, "fremd", Some(cal.id)))
            .is_err()
    );
    // Ausgeblendet: gilt als nicht gewählt.
    db.run(|c| store::set_local(c, false)).unwrap();
    assert_eq!(
        db.run(|c| store::invite_calendar(c, &acc.id)).unwrap(),
        None
    );
    db.run(|c| store::set_local(c, true)).unwrap();
    db.run(|c| store::set_invite_calendar(c, &acc.id, None))
        .unwrap();
    assert_eq!(
        db.run(|c| store::invite_calendar(c, &acc.id)).unwrap(),
        None
    );
}
