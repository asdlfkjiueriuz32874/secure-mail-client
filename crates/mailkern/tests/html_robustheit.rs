//! Robustheitstests für die HTML-Ansicht (Fuzzing mit begrenzten Eingaben,
//! deterministisch). Erwartung: kein Absturz, endliche Laufzeit, und das
//! Ergebnis enthält nie ausführbare oder nachladende Bestandteile.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use mailkern::html_view;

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

const BAUSTEINE: &[&str] = &[
    "<a href=\"https://example.org/x\">",
    "</a>",
    "<a href=\"javascript:alert(1)\">",
    "<a>",
    "<img src=\"https://t.example.org/p.png\">",
    "<img src=\"cid:x@example.org\">",
    "<img src=x onerror=alert(1)>",
    "<script>alert(1)</script>",
    "<style>*{background:url(https://t.example.org)}</style>",
    "<p style=\"background:url(https://t.example.org)\">",
    "<svg><a href=\"https://e.example.org\">s</a></svg>",
    "<table><tr><td>",
    "</td></tr></table>",
    "<!--",
    "-->",
    "<![CDATA[",
    "]]>",
    "&lt;a href=",
    "\"",
    "'",
    "<",
    ">",
    "smc-img-",
    "smc-link-",
    ":0\"",
    "<math><mi xlink:href=\"javascript:1\">",
    "<iframe srcdoc=\"<script>1</script>\">",
    "<form><button formaction=https://e.example.org>",
    "<base href=https://e.example.org/>",
    "\u{202e}",
    "\0",
    "<span title=\"<a href=x>\">",
    "<a href=\"mailto:%40%40\">",
    "<a href=\"https://example.org/%ZZ\">",
];

/// Prüft jedes Element im Ergebnis. „<“ steht dort nur am Anfang eines
/// Elements (Text und Attributwerte sind maskiert bzw. bereinigt); gleiche
/// Zeichenfolgen als Text sind harmlos.
fn check_tags(body: &str, input: &str) {
    for part in body.split('<').skip(1) {
        let tag = part.split('>').next().unwrap_or("").to_ascii_lowercase();
        let name = tag
            .trim_start_matches('/')
            .split(|c: char| c.is_whitespace() || c == '/')
            .next()
            .unwrap_or("");
        assert!(
            ![
                "script", "a", "iframe", "form", "button", "input", "svg", "math", "base", "style",
                "link", "meta", "object", "embed",
            ]
            .contains(&name),
            "Element {name} bei {input:?}"
        );
        // Attributnamen (Werte in Anführungszeichen ausgeblendet).
        let names: String = tag.split('"').step_by(2).collect::<Vec<_>>().join("\"\"");
        for bad in [
            "href=",
            " on",
            "srcdoc",
            "formaction",
            "xlink",
            "background=",
        ] {
            assert!(!names.contains(bad), "{bad} in <{tag}> bei {input:?}");
        }
        // Werte: kein Nachladen über Stile, keine Skriptadressen.
        if let Some(i) = tag.find("style=\"") {
            let v = tag[i + 7..].split('"').next().unwrap_or("");
            assert!(
                !v.contains("url(") && !v.contains("javascript"),
                "Stil {v:?}"
            );
        }
        if let Some(i) = tag.find("src=\"") {
            assert!(
                tag[i..].starts_with("src=\"data:image/"),
                "Bildquelle in <{tag}>"
            );
        }
    }
}

#[test]
fn zufaellige_html_dokumente() {
    let mut rng = Rng(0x5eed_1234_abcd_0017);
    let start = Instant::now();
    for _ in 0..1500 {
        let mut html = String::new();
        for _ in 0..1 + rng.below(40) {
            html.push_str(BAUSTEINE[rng.below(BAUSTEINE.len())]);
            if rng.below(3) == 0 {
                html.push_str("Text ");
            }
        }
        let raw = format!(
            "From: a@example.org\r\nSubject: F\r\nContent-Type: text/html; charset=utf-8\r\n\r\n{html}\r\n"
        );
        let Ok(Some(p)) = html_view::prepare(raw.as_bytes()) else {
            continue;
        };
        for u in p.remote_urls() {
            assert!(u.starts_with("https://"), "nur HTTPS zum Laden vorgemerkt");
        }
        let r = html_view::finish(p, &HashMap::new());
        // Nur der Inhalt (der Kopf mit eigenem Stil gehört zur App).
        let body = r.html.split_once("<body>").map(|(_, b)| b).unwrap_or("");
        check_tags(body, &html);
        for link in &r.links {
            assert!(
                link.href.starts_with("https://")
                    || link.href.starts_with("http://")
                    || link.href.starts_with("mailto:"),
                "Linkziel {:?}",
                link.href
            );
        }
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "Laufzeit begrenzt"
        );
    }
}

#[test]
fn tiefe_verschachtelung_und_grosse_eingabe() {
    let tief = "<div>".repeat(5000) + "x" + &"</div>".repeat(5000);
    let viele = "<a href=\"https://example.org/\">l</a>".repeat(2000);
    let bilder = "<img src=\"https://t.example.org/p.png\">".repeat(500);
    for html in [tief, viele, bilder] {
        let raw = format!(
            "From: a@example.org\r\nSubject: F\r\nContent-Type: text/html\r\n\r\n{html}\r\n"
        );
        let t = Instant::now();
        if let Ok(Some(p)) = html_view::prepare(raw.as_bytes()) {
            assert!(p.remote_urls().len() <= html_view::MAX_IMAGES);
            let r = html_view::finish(p, &HashMap::new());
            assert!(r.links.len() <= html_view::MAX_LINKS);
            assert!(r.remote_images <= html_view::MAX_IMAGES);
        }
        assert!(t.elapsed() < Duration::from_secs(20));
    }
    // Zu großes HTML: sauberer Fehler.
    let gross = "a".repeat(mailkern::mime::MAX_TEXT + 10);
    let raw =
        format!("From: a@example.org\r\nSubject: F\r\nContent-Type: text/html\r\n\r\n{gross}\r\n");
    assert!(html_view::prepare(raw.as_bytes()).is_err());
}
