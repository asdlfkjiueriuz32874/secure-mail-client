//! Bug 30 (Links in der Notiz eines Termins) und Feature 38 (Erinnerung je
//! Termin): Link-Erkennung mit Negativfällen, Erinnerung setzen/lesen,
//! „Keine“ unterdrückt die Standard-Erinnerung. Nur synthetische Daten.

use std::sync::Arc;

use mailkern::dav::ical::{self, AlarmChoice, EventInput, Timing};
use mailkern::dav::store;
use mailkern::dav::{self, ItemView};
use mailkern::store::{Db, VaultDb};
use tresor::{KdfParams, Vault};

#[test]
fn links_aus_der_notiz() {
    let text = "Einwahl: https://meet.example.org/raum?id=7, Unterlagen unter www.example.com/doku.\n\
                Doppelt: https://meet.example.org/raum?id=7 und (http://example.net/a).";
    assert_eq!(
        dav::text_links(text),
        [
            "https://meet.example.org/raum?id=7",
            "https://www.example.com/doku",
            "http://example.net/a",
        ]
    );
}

#[test]
fn keine_fremden_schemata_und_grenzen() {
    for bad in [
        "javascript:alert(1)",
        "file:///etc/passwd",
        "data:text/html,x",
        "mailto:a@example.org",
        "ftp://example.org/x",
        "https://",
        "https://user:geheim@example.org/",
        "https://exa\u{202e}mple.org/",
        "http://",
    ] {
        assert!(dav::text_links(bad).is_empty(), "{bad}");
    }
    let many: String = (0..80)
        .map(|i| format!("https://example.org/{i} "))
        .collect();
    assert_eq!(dav::text_links(&many).len(), dav::MAX_TEXT_LINKS);
    let long = format!("https://example.org/{}", "a".repeat(3000));
    assert!(dav::text_links(&long).is_empty());
}

fn termin() -> String {
    let input = EventInput {
        summary: "Abstimmung".into(),
        location: String::new(),
        description: String::new(),
        timing: Timing::Timed {
            start: 1_796_374_800,
            end: 1_796_378_400,
        },
    };
    ical::new_event("t@example.org", &input, 1_796_000_000).unwrap()
}

#[test]
fn erinnerung_setzen_und_lesen() {
    let raw = termin();
    assert_eq!(ical::alarm_choice(&raw), AlarmChoice::Default);
    for (m, trigger) in [
        (15, "-PT15M"),
        (30, "-PT30M"),
        (60, "-PT1H"),
        (1440, "-P1D"),
    ] {
        let r = ical::set_alarm(&raw, AlarmChoice::Before { minutes: m }, 1_796_000_100).unwrap();
        assert!(r.contains(&format!("TRIGGER:{trigger}")), "{r}");
        assert_eq!(ical::alarm_choice(&r), AlarmChoice::Before { minutes: m });
        assert_eq!(
            ical::alarms(&r),
            [ical::Trigger::Start(-(i64::from(m) * 60))]
        );
        // Wechsel ersetzt, statt eine zweite Erinnerung anzuhängen.
        let r2 = ical::set_alarm(&r, AlarmChoice::Before { minutes: 15 }, 1_796_000_200).unwrap();
        assert_eq!(r2.matches("BEGIN:VALARM").count(), 1);
    }
    let none = ical::set_alarm(&raw, AlarmChoice::None, 1_796_000_100).unwrap();
    assert!(none.contains("ACTION:NONE"));
    assert_eq!(ical::alarm_choice(&none), AlarmChoice::None);
    assert!(ical::alarm_disabled(&none));
    assert!(ical::alarms(&none).is_empty());
    let back = ical::set_alarm(&none, AlarmChoice::Default, 1_796_000_200).unwrap();
    assert_eq!(ical::alarm_choice(&back), AlarmChoice::Default);
    assert!(!back.contains("VALARM"));
    // Ungültige Vorlaufzeit.
    assert!(ical::set_alarm(&raw, AlarmChoice::Before { minutes: 7 }, 0).is_err());
}

#[test]
fn fremde_erinnerungen_bleiben_ohne_aenderung() {
    let raw = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:x@example.org\r\nDTSTART:20261204T090000Z\r\nDTEND:20261204T100000Z\r\nSUMMARY:Serie\r\nRRULE:FREQ=WEEKLY;COUNT=3\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nEND:VALARM\r\nBEGIN:VALARM\r\nACTION:AUDIO\r\nTRIGGER:-PT2M\r\nEND:VALARM\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:x@example.org\r\nRECURRENCE-ID:20261211T090000Z\r\nDTSTART:20261211T100000Z\r\nDTEND:20261211T110000Z\r\nSUMMARY:Verschoben\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT5M\r\nEND:VALARM\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    assert_eq!(ical::alarm_choice(raw), AlarmChoice::Custom);
    assert_eq!(ical::set_alarm(raw, AlarmChoice::Custom, 0).unwrap(), raw);
    // Neue Wahl ersetzt nur die Erinnerungen des Haupttermins; die Ausnahme
    // der Serie behält ihre.
    let r = ical::set_alarm(raw, AlarmChoice::Before { minutes: 30 }, 1_796_000_000).unwrap();
    assert_eq!(r.matches("BEGIN:VALARM").count(), 2);
    assert!(r.contains("TRIGGER:-PT5M") && r.contains("TRIGGER:-PT30M"));
    assert!(!r.contains("TRIGGER:-PT10M") && !r.contains("TRIGGER:-PT2M"));
    assert!(r.contains("RRULE:FREQ=WEEKLY;COUNT=3"));
}

#[test]
fn keine_erinnerung_unterdrueckt_den_standard() {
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
    db.run(|c| store::set_local(c, true)).unwrap();
    let cal = db
        .run(|c| store::list_collections(c))
        .unwrap()
        .into_iter()
        .find(|c| c.local && c.kind == "calendar")
        .unwrap();
    let coll = db.run(|c| store::collection(c, cal.id)).unwrap();
    let raw = termin();
    let none = ical::set_alarm(&raw, AlarmChoice::None, 1_796_000_100).unwrap();
    let a = db
        .run(|c| store::local_store_new(c, &coll, "a", &raw))
        .unwrap();
    let b = db
        .run(|c| {
            store::local_store_new(
                c,
                &coll,
                "b",
                &none.replace("t@example.org", "b@example.org"),
            )
        })
        .unwrap();
    let utc = jiff::tz::TimeZone::UTC;
    let start = 1_796_374_800;
    let r = db
        .run(|c| store::reminders(c, start - 7200, start + 7200, Some(15), &utc))
        .unwrap();
    // Standard nur für den Termin ohne eigene Wahl.
    assert_eq!(r.iter().map(|x| x.item_id).collect::<Vec<_>>(), [a]);
    assert!(!r.iter().any(|x| x.item_id == b));

    // Ansicht zeigt Wahl und Links.
    let item = db.run(|c| store::item(c, b)).unwrap();
    match dav::view(&item, &utc) {
        ItemView::Event {
            server: Some(v), ..
        } => {
            assert_eq!(v.alarm, AlarmChoice::None);
            assert!(v.links.is_empty());
        }
        _ => panic!(),
    }
}
