//! Robustheitstests für iCalendar, vCard und WebDAV-XML vom Server
//! (Fuzzing mit begrenzten Eingaben, deterministisch). Erwartung: kein
//! Absturz, keine Endlosschleife, Ergebnis oder sauberer Fehler; Ausgaben
//! bleiben bereinigt.

use std::time::{Duration, Instant};

use mailkern::dav::{ical, xml};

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

const ICS: &str = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:x\r\nDTSTART;TZID=Europe/Berlin:20261204T100000\r\nDTEND;TZID=Europe/Berlin:20261204T110000\r\nRRULE:FREQ=WEEKLY;BYDAY=MO,WE;INTERVAL=2;UNTIL=20270101T000000Z\r\nEXDATE;TZID=Europe/Berlin:20261207T100000\r\nSUMMARY:A\\, B\r\nDESCRIPTION:a\\nb\r\n folded\r\nBEGIN:VALARM\r\nTRIGGER:-PT5M\r\nEND:VALARM\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
const VCF: &str = "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Bob\r\nN:B;Bob;;;\r\nitem1.EMAIL;TYPE=INTERNET:bob@example.org\r\nitem1.X-ABLabel:x\r\nTEL;TYPE=\"cell,voice\":+49 1\r\nORG:A\\;B;C\r\nEND:VCARD\r\n";
const XML: &str = r#"<d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><d:response><d:href>/a/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/><c:calendar/></d:resourcetype><d:displayname>A &amp; B &#x41;</d:displayname><c:calendar-data><![CDATA[BEGIN:VCALENDAR]]></c:calendar-data></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"#;

const BAUSTEINE: &[&str] = &[
    "\r\n",
    "\r\n ",
    ":",
    ";",
    "=",
    "\"",
    "\\",
    "BEGIN:VEVENT\r\n",
    "END:VEVENT\r\n",
    "RRULE:FREQ=DAILY\r\n",
    "DTSTART:99999999T999999Z\r\n",
    "\u{202e}",
    "\u{0}",
    "<",
    ">",
    "&",
    "&#0;",
    "&#xD800;",
    "<![CDATA[",
    "]]>",
    "<d:response>",
    "</d:response>",
    "<!DOCTYPE x>",
    "xmlns:d=\"DAV:\"",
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
                let len = rng.below((v.len() - i).min(128));
                let chunk: Vec<char> = v[i..i + len].to_vec();
                for _ in 0..rng.below(20) {
                    v.extend_from_slice(&chunk);
                }
            }
            _ => {}
        }
        v.truncate(128 * 1024);
    }
    v.into_iter().collect()
}

fn pruefe(s: &str) {
    let t = Instant::now();
    if let Ok(e) = ical::event(s) {
        assert!(!e.summary.contains('\u{202e}') && !e.summary.contains('\u{0}'));
        let tz = jiff::tz::TimeZone::get("Europe/Berlin").unwrap();
        let (o, _) = ical::occurrences(&e, 0, 4_102_444_800, &tz);
        assert!(o.len() <= 1000);
    }
    if let Ok(c) = ical::contact(s) {
        assert!(c.emails.len() <= 50 && c.phones.len() <= 50);
        assert!(!c.full_name.contains('\u{202e}'));
    }
    let _ = xml::multistatus(s.as_bytes());
    assert!(
        t.elapsed() < Duration::from_secs(5),
        "zu langsam: {:?}",
        t.elapsed()
    );
}

#[test]
fn zufaellige_veraenderungen() {
    let mut rng = Rng(0xDA7_CA1E_0D42_0001);
    for runde in 0..3000 {
        let samen = [ICS, VCF, XML][runde % 3];
        pruefe(&mutate(&mut rng, samen));
    }
}

#[test]
fn reiner_zufall() {
    let mut rng = Rng(0x1CA1_C0DE_0000_0007);
    for _ in 0..1000 {
        let len = rng.below(4096);
        let raw: Vec<u8> = (0..len).map(|_| rng.next() as u8).collect();
        pruefe(&String::from_utf8_lossy(&raw));
        let _ = xml::multistatus(&raw);
    }
}

#[test]
fn viele_zeilen_und_tiefe() {
    let viele = "X-A:b\r\n".repeat(30_000);
    assert!(ical::parse(&viele).is_err());
    let tief = "BEGIN:VEVENT\r\n".repeat(10_000);
    pruefe(&tief);
}
