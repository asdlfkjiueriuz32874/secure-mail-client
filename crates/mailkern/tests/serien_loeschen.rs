//! #159: Nur einen Termin einer Serie löschen (EXDATE), ohne die Serie zu
//! löschen. Zeitzone, Sommer-/Winterzeit, Ausnahmen, ganztägige und
//! UTC-Serien; Negativfälle. Nur synthetische Daten.

use jiff::tz::TimeZone;
use mailkern::Error;
use mailkern::dav::ical;

fn berlin() -> TimeZone {
    TimeZone::get("Europe/Berlin").unwrap()
}

/// Wöchentlich montags 09:00 Berlin ab 5.10.2026, 6×; 19.10. entfällt,
/// 12.10. auf 11:00 verschoben.
const SERIE: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:jf@example.org\r\nDTSTAMP:20261001T000000Z\r\nDTSTART;TZID=Europe/Berlin:20261005T090000\r\nDTEND;TZID=Europe/Berlin:20261005T093000\r\nRRULE:FREQ=WEEKLY;COUNT=6\r\nEXDATE;TZID=Europe/Berlin:20261019T090000\r\nSUMMARY:Jour fixe\r\nSEQUENCE:2\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT15M\r\nEND:VALARM\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:jf@example.org\r\nRECURRENCE-ID;TZID=Europe/Berlin:20261012T090000\r\nDTSTART;TZID=Europe/Berlin:20261012T110000\r\nDTEND;TZID=Europe/Berlin:20261012T113000\r\nSUMMARY:Jour fixe (später)\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

const NOW: i64 = 1_796_000_000;

fn at(y: i16, m: i8, d: i8, h: i8, min: i8) -> i64 {
    berlin()
        .to_timestamp(jiff::civil::date(y, m, d).at(h, min, 0, 0))
        .unwrap()
        .as_second()
}

fn starts(raw: &str) -> Vec<i64> {
    let e = ical::event(raw).unwrap();
    ical::occurrences(&e, at(2026, 9, 1, 0, 0), at(2027, 6, 1, 0, 0), &berlin())
        .0
        .into_iter()
        .map(|o| o.start)
        .collect()
}

#[test]
fn ein_vorkommen_loeschen_nach_zeitumstellung() {
    let tz = berlin();
    let vorher = starts(SERIE);
    assert!(vorher.contains(&at(2026, 10, 26, 9, 0)));
    // 26.10. liegt nach dem Ende der Sommerzeit (25.10.).
    let r = ical::delete_occurrence(SERIE, at(2026, 10, 26, 9, 0), &tz, NOW).unwrap();
    assert!(
        r.contains("EXDATE;TZID=Europe/Berlin:20261026T090000"),
        "{r}"
    );
    let nachher = starts(&r);
    assert_eq!(nachher.len(), vorher.len() - 1);
    assert!(!nachher.contains(&at(2026, 10, 26, 9, 0)));
    // Alles andere bleibt: vorhandene Ausnahme, altes EXDATE, Erinnerung,
    // Regel; SEQUENCE steigt.
    assert!(nachher.contains(&at(2026, 10, 12, 11, 0)));
    assert!(r.contains("EXDATE;TZID=Europe/Berlin:20261019T090000"));
    assert!(r.contains("RRULE:FREQ=WEEKLY;COUNT=6"));
    assert!(r.contains("TRIGGER:-PT15M"));
    assert!(r.contains("RECURRENCE-ID;TZID=Europe/Berlin:20261012T090000"));
    let e = ical::event(&r).unwrap();
    assert!(e.recurring());
    assert!(r.contains("SEQUENCE:3\r\n"), "{r}");
    assert!(!r.contains("SEQUENCE:2\r\n"));
    assert_eq!(r.matches("UID:jf@example.org").count(), 2);
}

#[test]
fn verschobene_ausnahme_loeschen() {
    let tz = berlin();
    // Per angezeigtem Beginn (11:00) und per ursprünglichem Beginn (09:00).
    for start in [at(2026, 10, 12, 11, 0), at(2026, 10, 12, 9, 0)] {
        let r = ical::delete_occurrence(SERIE, start, &tz, NOW).unwrap();
        assert!(!r.contains("RECURRENCE-ID"), "{r}");
        assert!(!r.contains("Jour fixe (später)"));
        assert!(r.contains("EXDATE;TZID=Europe/Berlin:20261012T090000"));
        let s = starts(&r);
        assert!(!s.contains(&at(2026, 10, 12, 11, 0)));
        assert!(!s.contains(&at(2026, 10, 12, 9, 0)));
        assert_eq!(s.len(), starts(SERIE).len() - 1);
    }
}

#[test]
fn alle_vorkommen_einzeln_loeschen() {
    let tz = berlin();
    let mut raw = SERIE.to_owned();
    for s in starts(SERIE) {
        raw = ical::delete_occurrence(&raw, s, &tz, NOW).unwrap();
    }
    assert!(starts(&raw).is_empty());
    // Bleibt ein gültiger Termin.
    assert!(ical::event(&raw).unwrap().recurring());
}

#[test]
fn ganztaegige_serie() {
    let tz = berlin();
    let raw = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:g@example.org\r\nDTSTAMP:20261001T000000Z\r\nDTSTART;VALUE=DATE:20261005\r\nDTEND;VALUE=DATE:20261006\r\nRRULE:FREQ=DAILY;COUNT=3\r\nSUMMARY:Messe\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let s = starts(raw);
    assert_eq!(s.len(), 3);
    let r = ical::delete_occurrence(raw, s[1], &tz, NOW).unwrap();
    assert!(r.contains("EXDATE;VALUE=DATE:20261006"), "{r}");
    assert_eq!(starts(&r), vec![s[0], s[2]]);
    assert!(r.contains("SEQUENCE:1\r\n"));
}

#[test]
fn utc_serie() {
    let tz = berlin();
    let raw = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:u@example.org\r\nDTSTAMP:20261001T000000Z\r\nDTSTART:20261005T070000Z\r\nDTEND:20261005T073000Z\r\nRRULE:FREQ=DAILY;COUNT=3\r\nSUMMARY:Abgleich\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let s = starts(raw);
    let r = ical::delete_occurrence(raw, s[2], &tz, NOW).unwrap();
    assert!(r.contains("EXDATE:20261007T070000Z"), "{r}");
    assert_eq!(starts(&r), vec![s[0], s[1]]);
}

#[test]
fn ungueltig() {
    let tz = berlin();
    // Kein Vorkommen: schon ausgeschlossen, falsche Uhrzeit, außerhalb.
    for start in [
        at(2026, 10, 19, 9, 0),
        at(2026, 10, 26, 10, 0),
        at(2026, 11, 16, 9, 0),
        at(2026, 9, 28, 9, 0),
    ] {
        assert!(
            matches!(
                ical::delete_occurrence(SERIE, start, &tz, NOW),
                Err(Error::NotFound)
            ),
            "{start}"
        );
    }
    // Kein wiederkehrender Termin.
    let einmal = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:e@example.org\r\nDTSTAMP:20261001T000000Z\r\nDTSTART;TZID=Europe/Berlin:20261005T090000\r\nDTEND;TZID=Europe/Berlin:20261005T093000\r\nSUMMARY:Einmal\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    assert!(ical::delete_occurrence(einmal, at(2026, 10, 5, 9, 0), &tz, NOW).is_err());
    // Kein Kalenderobjekt.
    assert!(ical::delete_occurrence("kaputt", at(2026, 10, 5, 9, 0), &tz, NOW).is_err());
    assert!(ical::delete_occurrence("", 0, &tz, NOW).is_err());
}

/// Organisator mit Teilnehmern: Nach dem Löschen eines Vorkommens geht die
/// geänderte Serie als Einladung an alle (keine Absage der ganzen Serie);
/// Zusagen bleiben, weil sich die Zeit der Serie nicht ändert.
#[test]
fn teilnehmer_bekommen_die_geaenderte_serie() {
    use mailkern::dav::invite;
    let tz = berlin();
    let org = invite::Organizer {
        email: "alice@example.org".into(),
        name: "Alice".into(),
    };
    let wer = vec!["bob@example.org".to_owned(), "carl@example.org".to_owned()];
    let geplant = invite::plan_invites(None, SERIE, &org, &wer).unwrap().data;
    // Bob hat zugesagt.
    let zugesagt = geplant.replace("ATTENDEE;", "ATTENDEE;PARTSTAT=ACCEPTED;");
    let neu = ical::delete_occurrence(&zugesagt, at(2026, 10, 26, 9, 0), &tz, NOW).unwrap();
    let plan = invite::plan_invites(Some(&zugesagt), &neu, &org, &wer).unwrap();
    assert_eq!(plan.request_to, wer);
    assert!(plan.cancel_to.is_empty());
    assert!(
        plan.data
            .contains("EXDATE;TZID=Europe/Berlin:20261026T090000")
    );
    assert!(plan.data.contains("PARTSTAT=ACCEPTED"));
    // Ohne Änderung: keine Einladung.
    let gleich = invite::plan_invites(Some(&zugesagt), &zugesagt, &org, &wer).unwrap();
    assert!(gleich.request_to.is_empty());
}
