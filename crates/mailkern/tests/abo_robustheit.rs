//! Robustheitstests für abonnierte Kalenderdateien (fremde Eingabe vom
//! Netz): zufällige Veränderungen mit begrenzter Größe, deterministisch.
//! Erwartung: kein Absturz, keine Endlosschleife, Ergebnis oder sauberer
//! Fehler; jedes erzeugte Objekt ist für sich lesbar und begrenzt.

use std::time::{Duration, Instant};

use mailkern::dav::{ical, subscription};

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

const FEED: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTIMEZONE\r\nTZID:Europe/Berlin\r\nBEGIN:STANDARD\r\nDTSTART:19701025T030000\r\nTZOFFSETFROM:+0200\r\nTZOFFSETTO:+0100\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\nBEGIN:VEVENT\r\nUID:a@example.org\r\nDTSTART;TZID=Europe/Berlin:20261207T090000\r\nDTEND;TZID=Europe/Berlin:20261207T093000\r\nRRULE:FREQ=WEEKLY;BYDAY=MO;COUNT=6\r\nEXDATE;TZID=Europe/Berlin:20261221T090000\r\nSUMMARY:Jour fixe\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:a@example.org\r\nRECURRENCE-ID;TZID=Europe/Berlin:20261214T090000\r\nDTSTART;TZID=Europe/Berlin:20261214T110000\r\nDTEND;TZID=Europe/Berlin:20261214T113000\r\nSTATUS:CANCELLED\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:b@example.org\r\nDTSTART;VALUE=DATE:20261224\r\nDTEND;VALUE=DATE:20261226\r\nSUMMARY:Ferien\r\nBEGIN:VALARM\r\nTRIGGER:-PT5M\r\nEND:VALARM\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

const BAUSTEINE: &[&str] = &[
    "\r\n",
    "\r\n ",
    ":",
    ";",
    "BEGIN:VEVENT\r\n",
    "END:VEVENT\r\n",
    "BEGIN:VCALENDAR\r\n",
    "END:VCALENDAR\r\n",
    "RECURRENCE-ID:20261214T090000Z\r\n",
    "RRULE:FREQ=DAILY\r\n",
    "UID:a@example.org\r\n",
    "TZID=Nirgendwo/X",
    "\u{202e}",
    "\u{0}",
];

fn mutate(rng: &mut Rng, input: &str) -> String {
    let mut v: Vec<char> = input.chars().collect();
    for _ in 0..1 + rng.below(8) {
        match rng.below(4) {
            0 if !v.is_empty() => {
                let i = rng.below(v.len());
                v[i] = char::from_u32(rng.below(0x3000) as u32).unwrap_or('?');
            }
            1 if !v.is_empty() => {
                let i = rng.below(v.len());
                let len = rng.below(v.len() - i);
                v.drain(i..i + len);
            }
            2 => {
                let i = rng.below(v.len() + 1);
                let b: Vec<char> = BAUSTEINE[rng.below(BAUSTEINE.len())].chars().collect();
                v.splice(i..i, b);
            }
            _ if !v.is_empty() => {
                let i = rng.below(v.len());
                let len = rng.below((v.len() - i).min(256));
                let chunk: Vec<char> = v[i..i + len].to_vec();
                for _ in 0..rng.below(40) {
                    v.extend_from_slice(&chunk);
                }
            }
            _ => {}
        }
        v.truncate(256 * 1024);
    }
    v.into_iter().collect()
}

fn pruefe(data: &[u8]) {
    let t = Instant::now();
    if let Ok(feed) = subscription::split_feed(data) {
        assert!(feed.objects.len() <= subscription::MAX_FEED_EVENTS);
        let tz = jiff::tz::TimeZone::get("Europe/Berlin").unwrap();
        for (_, o) in &feed.objects {
            assert!(o.len() <= ical::MAX_OBJECT);
            // Keine Erinnerung und kein einzelnes CR (Zeileneinschub).
            let lines = ical::parse(o).unwrap();
            assert!(
                !lines
                    .iter()
                    .any(|l| l.name == "BEGIN" && l.value.trim().eq_ignore_ascii_case("VALARM")),
                "{o:?}"
            );
            assert!(!o.replace("\r\n", "").contains('\r'), "{o:?}");
            let e = ical::event(o).expect("jedes Objekt ist lesbar");
            let (occ, _) = ical::occurrences(&e, 0, 4_102_444_800, &tz);
            assert!(occ.len() <= 1000);
        }
    }
    assert!(
        t.elapsed() < Duration::from_secs(5),
        "zu langsam: {:?}",
        t.elapsed()
    );
}

#[test]
fn zufaellige_veraenderungen() {
    let mut rng = Rng(0xAB0_CA1E_0D42_0001);
    for _ in 0..2000 {
        pruefe(mutate(&mut rng, FEED).as_bytes());
    }
}

#[test]
fn reiner_zufall_und_kaputtes_utf8() {
    let mut rng = Rng(0xAB0_C0DE_0000_0007);
    for _ in 0..500 {
        let len = rng.below(4096);
        let bytes: Vec<u8> = (0..len).map(|_| rng.next() as u8).collect();
        pruefe(&bytes);
    }
    assert!(subscription::split_feed(b"\xff\xfe\x00BEGIN:VCALENDAR").is_err());
}
