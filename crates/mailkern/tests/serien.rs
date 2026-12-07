//! Feature 36: Serientermine bearbeiten (nur dieser Termin / ganze Serie)
//! und einmalige Termine in eine Serie umwandeln. Zeitzone und Ausnahmen
//! bleiben stimmig; Negativfälle für ungültige Eingaben.

use jiff::tz::TimeZone;
use mailkern::Error;
use mailkern::dav::ical::{self, EventInput, Freq, Recurrence, RecurrenceEnd, Timing};

fn berlin() -> TimeZone {
    TimeZone::get("Europe/Berlin").unwrap()
}

/// Wöchentlich montags 09:00 Berlin ab 5.10.2026, 6×; 19.10. entfällt,
/// 12.10. auf 11:00 verschoben.
const SERIE: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:jf@example.org\r\nDTSTAMP:20261001T000000Z\r\nDTSTART;TZID=Europe/Berlin:20261005T090000\r\nDTEND;TZID=Europe/Berlin:20261005T093000\r\nRRULE:FREQ=WEEKLY;COUNT=6\r\nEXDATE;TZID=Europe/Berlin:20261019T090000\r\nSUMMARY:Jour fixe\r\nSEQUENCE:2\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT15M\r\nEND:VALARM\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:jf@example.org\r\nRECURRENCE-ID;TZID=Europe/Berlin:20261012T090000\r\nDTSTART;TZID=Europe/Berlin:20261012T110000\r\nDTEND;TZID=Europe/Berlin:20261012T113000\r\nSUMMARY:Jour fixe (später)\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

fn at(y: i16, m: i8, d: i8, h: i8, min: i8) -> i64 {
    berlin()
        .to_timestamp(jiff::civil::date(y, m, d).at(h, min, 0, 0))
        .unwrap()
        .as_second()
}

fn input(summary: &str, start: i64, end: i64) -> EventInput {
    EventInput {
        summary: summary.into(),
        location: String::new(),
        description: String::new(),
        timing: Timing::Timed { start, end },
    }
}

fn starts(raw: &str) -> Vec<(i64, Option<String>)> {
    let e = ical::event(raw).unwrap();
    ical::occurrences(&e, at(2026, 9, 1, 0, 0), at(2027, 1, 1, 0, 0), &berlin())
        .0
        .into_iter()
        .map(|o| (o.start, o.summary))
        .collect()
}

#[test]
fn nur_dieser_termin() {
    let tz = berlin();
    // 26.10. (nach Ende der Sommerzeit) auf 14:00 legen.
    let r = ical::edit_occurrence(
        SERIE,
        at(2026, 10, 26, 9, 0),
        &input(
            "Sondertermin",
            at(2026, 10, 26, 14, 0),
            at(2026, 10, 26, 15, 0),
        ),
        &tz,
        1_796_000_000,
    )
    .unwrap();
    assert!(
        r.contains("RECURRENCE-ID;TZID=Europe/Berlin:20261026T090000"),
        "{r}"
    );
    assert_eq!(r.matches("BEGIN:VEVENT").count(), 3);
    // Die Ausnahme erbt die Erinnerung, aber keine Regel.
    assert_eq!(r.matches("TRIGGER:-PT15M").count(), 2);
    assert_eq!(r.matches("RRULE").count(), 1);
    let s = starts(&r);
    assert!(s.contains(&(at(2026, 10, 26, 14, 0), Some("Sondertermin".into()))));
    assert!(!s.iter().any(|(t, _)| *t == at(2026, 10, 26, 9, 0)));
    // Übrige Serie unverändert.
    assert!(s.iter().any(|(t, _)| *t == at(2026, 11, 2, 9, 0)));

    // Schon verschobene Ausnahme (12.10., angezeigt um 11:00) erneut ändern:
    // bestehende Ausnahme wird ersetzt, keine zweite angelegt.
    let r2 = ical::edit_occurrence(
        &r,
        at(2026, 10, 12, 11, 0),
        &input(
            "Jour fixe (Raum B)",
            at(2026, 10, 12, 12, 0),
            at(2026, 10, 12, 12, 30),
        ),
        &tz,
        1_796_000_100,
    )
    .unwrap();
    assert_eq!(r2.matches("BEGIN:VEVENT").count(), 3);
    assert_eq!(
        r2.matches("RECURRENCE-ID;TZID=Europe/Berlin:20261012T090000")
            .count(),
        1
    );
    assert!(starts(&r2).contains(&(at(2026, 10, 12, 12, 0), Some("Jour fixe (Raum B)".into()))));
}

#[test]
fn ganze_serie_verschieben_mit_ausnahmen() {
    let tz = berlin();
    // Beginn eine Stunde später (10:00–10:45), Titel neu.
    let r = ical::edit_series(
        SERIE,
        &input(
            "Jour fixe neu",
            at(2026, 10, 5, 10, 0),
            at(2026, 10, 5, 10, 45),
        ),
        None,
        &tz,
        1_796_000_000,
    )
    .unwrap();
    // Zeitzone bleibt; Ausnahme und EXDATE mitverschoben.
    assert!(
        r.contains("DTSTART;TZID=Europe/Berlin:20261005T100000"),
        "{r}"
    );
    assert!(r.contains("DTEND;TZID=Europe/Berlin:20261005T104500"));
    assert!(r.contains("EXDATE;TZID=Europe/Berlin:20261019T100000"));
    assert!(r.contains("RECURRENCE-ID;TZID=Europe/Berlin:20261012T100000"));
    assert!(r.contains("RRULE:FREQ=WEEKLY;COUNT=6"));
    let s = starts(&r);
    // Ortszeit 10:00 auch nach der Zeitumstellung (26.10., 2.11.).
    assert!(s.contains(&(at(2026, 10, 5, 10, 0), None)));
    assert!(s.contains(&(at(2026, 10, 26, 10, 0), None)));
    assert!(s.contains(&(at(2026, 11, 9, 10, 0), None)));
    // Ausnahme (11:00) bleibt, 19.10. entfällt weiter.
    assert!(s.contains(&(at(2026, 10, 12, 11, 0), Some("Jour fixe (später)".into()))));
    assert!(!s.iter().any(|(t, _)| *t == at(2026, 10, 19, 10, 0)));
    let e = ical::event(&r).unwrap();
    assert_eq!(e.summary, "Jour fixe neu");

    // Nur Titel: Zeit, Regel und Ausnahmen bleiben unverändert.
    let t = ical::edit_series(
        SERIE,
        &input("Nur Titel", at(2026, 10, 5, 9, 0), at(2026, 10, 5, 9, 30)),
        None,
        &tz,
        1,
    )
    .unwrap();
    assert!(t.contains("DTSTART;TZID=Europe/Berlin:20261005T090000"));
    assert!(t.contains("RECURRENCE-ID;TZID=Europe/Berlin:20261012T090000"));
}

#[test]
fn einmalig_in_serie_und_zurueck() {
    let tz = berlin();
    let einmal = ical::new_event(
        "e@example.org",
        &input("Sport", at(2026, 12, 1, 18, 0), at(2026, 12, 1, 19, 0)),
        0,
    )
    .unwrap();
    assert!(ical::recurrence_info(&einmal).is_none());
    let woechentlich = Recurrence {
        freq: Freq::Weekly,
        interval: 2,
        end: RecurrenceEnd::Count { count: 3 },
    };
    let r = ical::edit_series(
        &einmal,
        &input("Sport", at(2026, 12, 1, 18, 0), at(2026, 12, 1, 19, 0)),
        Some(Some(woechentlich.clone())),
        &tz,
        1,
    )
    .unwrap();
    assert!(r.contains("RRULE:FREQ=WEEKLY;INTERVAL=2;COUNT=3"));
    assert_eq!(starts(&r).len(), 3);
    let info = ical::recurrence_info(&r).unwrap();
    assert_eq!(info.rule, Some(woechentlich));
    assert!(!info.exceptions);

    // Bis zu einem Datum (einschließlich).
    let bis = Recurrence {
        freq: Freq::Daily,
        interval: 1,
        end: RecurrenceEnd::Until {
            date: "2026-12-03".into(),
        },
    };
    let r = ical::edit_series(
        &einmal,
        &input("Sport", at(2026, 12, 1, 18, 0), at(2026, 12, 1, 19, 0)),
        Some(Some(bis)),
        &tz,
        1,
    )
    .unwrap();
    assert!(r.contains("UNTIL=20261203T235959Z"));
    assert_eq!(starts(&r).len(), 3);

    // Wiederholung entfernen: Ausnahmen und EXDATE entfallen.
    let r = ical::edit_series(
        SERIE,
        &input("Jour fixe", at(2026, 10, 5, 9, 0), at(2026, 10, 5, 9, 30)),
        Some(None),
        &tz,
        1,
    )
    .unwrap();
    assert!(!r.contains("RRULE") && !r.contains("EXDATE") && !r.contains("RECURRENCE-ID"));
    assert_eq!(r.matches("BEGIN:VEVENT").count(), 1);
    assert!(r.contains("TRIGGER:-PT15M"));
}

#[test]
fn fremde_regel_bleibt_und_wird_erkannt() {
    let raw = SERIE.replace(
        "RRULE:FREQ=WEEKLY;COUNT=6",
        "RRULE:FREQ=MONTHLY;BYMONTHDAY=5",
    );
    let info = ical::recurrence_info(&raw).unwrap();
    assert_eq!(info.rule, None);
    assert!(info.exceptions);
    let r = ical::edit_series(
        &raw,
        &input("X", at(2026, 10, 5, 9, 0), at(2026, 10, 5, 9, 30)),
        None,
        &berlin(),
        1,
    )
    .unwrap();
    assert!(r.contains("RRULE:FREQ=MONTHLY;BYMONTHDAY=5"));
}

#[test]
fn ungueltige_eingaben() {
    let tz = berlin();
    let i = input("X", at(2026, 10, 5, 9, 0), at(2026, 10, 5, 9, 30));
    for bad in [
        Recurrence {
            freq: Freq::Daily,
            interval: 0,
            end: RecurrenceEnd::Never,
        },
        Recurrence {
            freq: Freq::Daily,
            interval: 100,
            end: RecurrenceEnd::Never,
        },
        Recurrence {
            freq: Freq::Daily,
            interval: 1,
            end: RecurrenceEnd::Count { count: 0 },
        },
        Recurrence {
            freq: Freq::Daily,
            interval: 1,
            end: RecurrenceEnd::Count { count: 1000 },
        },
        Recurrence {
            freq: Freq::Daily,
            interval: 1,
            end: RecurrenceEnd::Until {
                date: "2026-10-04".into(),
            },
        },
        Recurrence {
            freq: Freq::Daily,
            interval: 1,
            end: RecurrenceEnd::Until {
                date: "kein Datum".into(),
            },
        },
    ] {
        assert!(
            matches!(
                ical::edit_series(SERIE, &i, Some(Some(bad.clone())), &tz, 1),
                Err(Error::InvalidInput(_))
            ),
            "{bad:?}"
        );
    }
    // Ganztägig lässt sich bei Serien nicht umstellen.
    let ganz = EventInput {
        timing: ical::all_day("2026-10-05", "2026-10-05").unwrap(),
        ..i.clone()
    };
    assert!(matches!(
        ical::edit_series(SERIE, &ganz, None, &tz, 1),
        Err(Error::InvalidInput(_))
    ));
    assert!(matches!(
        ical::edit_occurrence(SERIE, at(2026, 10, 26, 9, 0), &ganz, &tz, 1),
        Err(Error::InvalidInput(_))
    ));
    // Kein Vorkommen zu diesem Zeitpunkt, abgesagtes (EXDATE) ebenso.
    assert!(matches!(
        ical::edit_occurrence(SERIE, at(2026, 10, 27, 9, 0), &i, &tz, 1),
        Err(Error::NotFound)
    ));
    assert!(matches!(
        ical::edit_occurrence(SERIE, at(2026, 10, 19, 9, 0), &i, &tz, 1),
        Err(Error::NotFound)
    ));
    // Einmaliger Termin hat keine Vorkommen zum Bearbeiten.
    let einmal = ical::new_event("e@example.org", &i, 0).unwrap();
    assert!(ical::edit_occurrence(&einmal, at(2026, 10, 5, 9, 0), &i, &tz, 1).is_err());
    // Leerer Titel.
    assert!(
        ical::edit_series(
            SERIE,
            &input(" ", at(2026, 10, 5, 9, 0), at(2026, 10, 5, 9, 30)),
            None,
            &tz,
            1
        )
        .is_err()
    );
}
