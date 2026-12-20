//! #173: Robustheitstests für die Notiz eines Termins als HTML (Text und
//! `X-ALT-DESC`), Fuzzing mit begrenzten Eingaben, deterministisch.
//! Erwartung: kein Absturz, keine Endlosschleife, Ergebnis oder sauberer
//! Fehler; das Dokument bleibt bereinigt, Markierungen `[n]` passen zur
//! Linkliste, die Liste enthält nur Web-Adressen.

use std::time::{Duration, Instant};

use mailkern::dav;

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

const BASIS: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:r@example.org\r\n\
    DTSTART:20261222T090000Z\r\nDTEND:20261222T100000Z\r\nSUMMARY:R\r\n\
    DESCRIPTION:Einwahl https://meet.example.org/r?id=1\\, www.example.com/a.\\nZeile 2\r\n\
    X-ALT-DESC;FMTTYPE=text/html:<p>Hallo <a href=\"https://example.org/x\">X</a></p>\r\n\
    END:VEVENT\r\nEND:VCALENDAR\r\n";

const BAUSTEINE: &[&str] = &[
    "\r\n",
    "\r\n ",
    "\\n",
    "\\,",
    "\\;",
    "\\\\",
    ":",
    ";",
    "https://",
    "http://",
    "www.",
    "example.org/",
    "(",
    ")",
    "[",
    "]",
    ".",
    "<a href=\"https://a.example.org/\">",
    "<a href=\"javascript:alert(1)\">",
    "<a href=\"mailto:x@example.org\">",
    "</a>",
    "<script>",
    "</script>",
    "<img src=\"https://t.example.com/p.gif\">",
    "<style>",
    "<!--",
    "-->",
    "&",
    "&#0;",
    "\u{202e}",
    "\u{0}",
    "\u{7}",
    "ä",
    "X-ALT-DESC;FMTTYPE=text/html:",
    "DESCRIPTION:",
    "END:VEVENT\r\n",
    "BEGIN:VEVENT\r\n",
];

fn mutate(rng: &mut Rng, input: &str) -> String {
    let mut s: Vec<char> = input.chars().collect();
    for _ in 0..=rng.below(8) {
        let at = rng.below(s.len() + 1);
        match rng.below(3) {
            0 => {
                let b = BAUSTEINE[rng.below(BAUSTEINE.len())];
                for (k, c) in b.chars().enumerate() {
                    s.insert(at + k, c);
                }
            }
            1 if !s.is_empty() => {
                let end = (at + rng.below(12)).min(s.len());
                s.drain(at.min(end)..end);
            }
            _ => {
                let c = char::from_u32((rng.next() % 0x3000) as u32).unwrap_or('x');
                s.insert(at, c);
            }
        }
    }
    s.into_iter().collect()
}

fn pruefe(raw: &str) {
    let t = Instant::now();
    let out = dav::event_description(raw);
    assert!(t.elapsed() < Duration::from_secs(2), "zu langsam");
    let Ok(Some(d)) = out else {
        return;
    };
    let lower = d.html.to_ascii_lowercase();
    assert!(!lower.contains("<script"), "Skript im Dokument");
    // Nur echte Tags prüfen: `<` im Text erscheint immer als `&lt;`.
    let body = lower.split("<body>").nth(1).unwrap_or("");
    for tag in body
        .split('<')
        .skip(1)
        .map(|t| &t[..t.find('>').unwrap_or(t.len())])
    {
        assert!(!tag.starts_with("a ") && tag != "a", "Anker: <{tag}>");
        assert!(!tag.contains("href"), "anklickbarer Link: <{tag}>");
        assert!(!tag.contains("javascript:"), "<{tag}>");
        assert!(!tag.contains(" on"), "Ereignis-Attribut: <{tag}>");
        assert!(!tag.contains("t.example.com"), "fremdes Bild: <{tag}>");
    }
    assert!(d.links.len() <= dav::MAX_TEXT_LINKS);
    for l in &d.links {
        assert!(
            l.is_empty() || l.starts_with("https://") || l.starts_with("http://"),
            "{l}"
        );
        assert!(!l.chars().any(char::is_control));
    }
    // Jede Markierung zeigt auf einen Eintrag der Liste; darüber hinaus nur,
    // wenn die Liste ihre Höchstzahl erreicht hat.
    let mut rest = d.html.as_str();
    while let Some(i) = rest.find("<sup class=\"smc-ref\">[") {
        rest = &rest[i + 22..];
        let n: usize = rest[..rest.find(']').unwrap()].parse().unwrap();
        assert!(n >= 1, "Nummer {n}");
        assert!(
            n <= d.links.len() || d.links.len() == dav::MAX_TEXT_LINKS,
            "Nummer {n} ohne Eintrag"
        );
    }
}

#[test]
fn zufaellige_veraenderungen() {
    let mut rng = Rng(0x173_173_173);
    for _ in 0..1500 {
        let raw = mutate(&mut rng, BASIS);
        pruefe(&raw);
    }
}

#[test]
fn viele_links_und_lange_notiz() {
    let many: String = (0..400)
        .map(|i| format!("https://l{i}.example.org/{} ", "x".repeat(i % 50)))
        .collect();
    let raw = BASIS.replace("DESCRIPTION:Einwahl", &format!("DESCRIPTION:{many}Einwahl"));
    let raw = raw.replace("X-ALT-DESC;FMTTYPE=text/html", "X-IGNORED");
    pruefe(&raw);
    let d = dav::event_description(&raw).unwrap().unwrap();
    assert_eq!(d.links.len(), dav::MAX_TEXT_LINKS);
    // Links über der Grenze bleiben ohne Markierung.
    assert!(!d.html.contains(&format!("[{}]", dav::MAX_TEXT_LINKS + 1)));

    let anchors: String = (0..400)
        .map(|i| format!("<a href=\"https://h{i}.example.org/\">{i}</a>"))
        .collect();
    let raw = BASIS.replace(
        "<p>Hallo <a href=\"https://example.org/x\">X</a></p>",
        &anchors,
    );
    pruefe(&raw);
}
