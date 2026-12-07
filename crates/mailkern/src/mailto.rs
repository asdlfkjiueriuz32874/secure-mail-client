//! `mailto:`-Links (RFC 6068) aus anderen Programmen.
//!
//! Fremde Eingabe: Übernommen werden nur Empfänger (Pfad und `to`), `cc`,
//! `bcc`, `subject` und `body`. Alle anderen Felder – insbesondere `attach`
//! und `from` – werden verworfen und nur mit ihrem Namen gemeldet. Grenzen
//! für Länge und Anzahl; Steuerzeichen werden entfernt. Das Ergebnis füllt
//! nur ein Schreibfenster vor; gesendet wird nie automatisch.

use serde::Serialize;

use crate::error::{Error, Result};

/// Größter angenommener Link.
pub const MAX_URL: usize = 32 * 1024;
/// Höchstzahl Empfänger (to, cc, bcc zusammen).
pub const MAX_RECIPIENTS: usize = 100;
/// Längste Adresse.
pub const MAX_ADDRESS: usize = 320;
/// Längster Betreff (Zeichen).
pub const MAX_SUBJECT: usize = 998;
/// Längster Text (Bytes).
pub const MAX_BODY: usize = 64 * 1024;
/// Höchstens so viele Namen verworfener Felder werden gemeldet.
const MAX_IGNORED: usize = 10;

/// Vorbelegung für das Schreibfenster.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailtoDraft {
    pub to: String,
    pub cc: String,
    pub bcc: String,
    pub subject: String,
    pub body: String,
    /// Namen verworfener Felder (z. B. `attach`), kleingeschrieben.
    pub ignored: Vec<String>,
}

fn invalid(m: &'static str) -> Error {
    Error::InvalidInput(m)
}

/// Prozent-Dekodierung (RFC 3986); `+` bleibt `+` (anders als in Formularen).
fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(h), Some(l)) = (
                (b[i + 1] as char).to_digit(16),
                (b[i + 2] as char).to_digit(16),
            )
        {
            out.push((h * 16 + l) as u8);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Entfernt Steuerzeichen; `keep_newlines` behält Zeilenumbrüche und Tabs.
fn clean(s: &str, keep_newlines: bool) -> String {
    s.replace("\r\n", "\n")
        .chars()
        .filter(|c| !c.is_control() || (keep_newlines && (*c == '\n' || *c == '\t')))
        .filter(|c| !matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .collect()
}

fn truncate_chars(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

fn truncate_bytes(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_owned();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_owned()
}

/// Empfängerliste: an Kommas trennen, leere und ungültige Einträge weglassen.
fn addresses(raw: &str, out: &mut Vec<String>, budget: &mut usize) {
    for part in raw.split(',') {
        let a = clean(part, false).trim().to_owned();
        if a.is_empty() || a.chars().count() > MAX_ADDRESS || !a.contains('@') {
            continue;
        }
        if *budget == 0 {
            return;
        }
        *budget -= 1;
        out.push(a);
    }
}

/// Liest einen `mailto:`-Link.
pub fn parse(url: &str) -> Result<MailtoDraft> {
    if url.len() > MAX_URL {
        return Err(invalid("Der mailto-Link ist zu lang"));
    }
    let rest = url
        .get(..7)
        .filter(|p| p.eq_ignore_ascii_case("mailto:"))
        .map(|_| &url[7..])
        .ok_or(invalid("Kein mailto-Link"))?;
    // Fragment gehört nicht zum Link (RFC 6068 Abschn. 2).
    let rest = rest.split('#').next().unwrap_or("");
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));

    let mut budget = MAX_RECIPIENTS;
    let (mut to, mut cc, mut bcc) = (Vec::new(), Vec::new(), Vec::new());
    let mut subject: Option<String> = None;
    let mut body: Option<String> = None;
    let mut ignored: Vec<String> = Vec::new();

    addresses(&percent_decode(path), &mut to, &mut budget);
    for field in query.split('&').filter(|f| !f.is_empty()) {
        let (k, v) = field.split_once('=').unwrap_or((field, ""));
        let key = percent_decode(k).to_ascii_lowercase();
        let value = percent_decode(v);
        match key.as_str() {
            "to" => addresses(&value, &mut to, &mut budget),
            "cc" => addresses(&value, &mut cc, &mut budget),
            "bcc" => addresses(&value, &mut bcc, &mut budget),
            // Bei Mehrfachangabe gilt der erste Wert.
            "subject" if subject.is_none() => {
                subject = Some(truncate_chars(clean(&value, false).trim(), MAX_SUBJECT));
            }
            "body" if body.is_none() => {
                body = Some(truncate_bytes(&clean(&value, true), MAX_BODY));
            }
            "subject" | "body" => {}
            other => {
                let name: String = other
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                    .take(32)
                    .collect();
                if !name.is_empty() && !ignored.contains(&name) && ignored.len() < MAX_IGNORED {
                    ignored.push(name);
                }
            }
        }
    }
    Ok(MailtoDraft {
        to: to.join(", "),
        cc: cc.join(", "),
        bcc: bcc.join(", "),
        subject: subject.unwrap_or_default(),
        body: body.unwrap_or_default(),
        ignored,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn einfache_links() {
        let d = parse("mailto:bob@example.org").unwrap();
        assert_eq!(d.to, "bob@example.org");
        let d = parse("MAILTO:bob@example.org,carol@example.org?subject=Hallo%20Welt&body=Zeile%201%0D%0AZeile%202").unwrap();
        assert_eq!(d.to, "bob@example.org, carol@example.org");
        assert_eq!(d.subject, "Hallo Welt");
        assert_eq!(d.body, "Zeile 1\nZeile 2");
        let d =
            parse("mailto:?to=bob@example.org&cc=c%40example.org&bcc=d@example.org&subject=a+b")
                .unwrap();
        assert_eq!(
            (d.to.as_str(), d.cc.as_str(), d.bcc.as_str()),
            ("bob@example.org", "c@example.org", "d@example.org")
        );
        // `+` ist in mailto kein Leerzeichen.
        assert_eq!(d.subject, "a+b");
        // Umlaute (UTF-8 prozentkodiert), Fragment wird ignoriert.
        let d = parse("mailto:bob@example.org?subject=Gr%C3%BC%C3%9Fe#teil").unwrap();
        assert_eq!(d.subject, "Grüße");
        // Leerer Link: leeres Schreibfenster.
        assert_eq!(parse("mailto:").unwrap(), MailtoDraft::default());
    }

    #[test]
    fn fremde_felder_werden_verworfen() {
        let d = parse(
            "mailto:bob@example.org?attach=%2Fetc%2Fpasswd&Attachment=x&from=mallory@example.com&In-Reply-To=%3Ca%40b%3E&body=Hi",
        )
        .unwrap();
        assert_eq!(d.body, "Hi");
        assert_eq!(d.ignored, ["attach", "attachment", "from", "in-reply-to"]);
        let s = serde_json::to_string(&d).unwrap();
        assert!(!s.contains("passwd") && !s.contains("mallory"), "{s}");
    }

    #[test]
    fn steuerzeichen_und_ungueltige_adressen() {
        let d = parse("mailto:bob@example.org%0D%0ABcc:%20eve@example.com?subject=Hallo%0D%0ABcc:%20eve@example.com&cc=ohne-at,%07x@example.org").unwrap();
        // Kopfzeilen lassen sich nicht einschleusen: keine Zeilenumbrüche.
        assert!(!d.to.contains('\n') && !d.to.contains('\r'));
        assert!(!d.subject.contains('\n') && !d.subject.contains('\r'));
        assert_eq!(d.cc, "x@example.org");
        // Richtungszeichen werden entfernt.
        let d = parse("mailto:bob@example.org?subject=a%E2%80%AEb").unwrap();
        assert_eq!(d.subject, "ab");
    }

    #[test]
    fn grenzen() {
        assert!(
            parse(&format!(
                "mailto:a@example.org?body={}",
                "x".repeat(MAX_URL)
            ))
            .is_err()
        );
        assert!(parse("https://example.org").is_err());
        assert!(parse("mail").is_err());
        let many = (0..150)
            .map(|i| format!("u{i}@example.org"))
            .collect::<Vec<_>>()
            .join(",");
        let d = parse(&format!("mailto:{many}?cc=x@example.org")).unwrap();
        assert_eq!(d.to.split(", ").count(), MAX_RECIPIENTS);
        assert_eq!(d.cc, "");
        let d = parse(&format!("mailto:?subject={}", "ä".repeat(2000))).unwrap();
        assert_eq!(d.subject.chars().count(), MAX_SUBJECT);
        let d = parse(&format!(
            "mailto:?subject=a&subject=b&body={}",
            "%C3%A4".repeat(5000)
        ))
        .unwrap();
        assert_eq!(d.subject, "a");
        assert!(d.body.len() <= MAX_BODY);
        let long = format!("mailto:{}@example.org", "a".repeat(400));
        assert_eq!(parse(&long).unwrap().to, "");
        let names = (0..20)
            .map(|i| format!("x{i}=1"))
            .collect::<Vec<_>>()
            .join("&");
        assert_eq!(
            parse(&format!("mailto:?{names}")).unwrap().ignored.len(),
            10
        );
    }

    #[test]
    fn kaputte_kodierung() {
        let d = parse("mailto:%zz@example.org?subject=%E2%28%A1&body=%").unwrap();
        assert_eq!(d.to, "%zz@example.org");
        assert!(d.subject.contains('\u{fffd}'));
        assert_eq!(d.body, "%");
    }

    /// Robustheit: zufällige Eingaben (begrenzt) führen nie zu Panik, und
    /// die Grenzen gelten immer.
    #[test]
    fn robust_gegen_zufaellige_eingaben() {
        let alphabet: &[u8] = b"mailto:?&=%,@#+abcxyzMAILTO0123456789ABCDEF \r\n\t\x00\x07\xc3\xa4";
        let mut seed = [0u8; 8];
        getrandom::fill(&mut seed).unwrap();
        let mut x = u64::from_le_bytes(seed) | 1;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        for _ in 0..3000 {
            let len = (next() % 400) as usize;
            let mut bytes: Vec<u8> = b"mailto:".to_vec();
            for _ in 0..len {
                bytes.push(alphabet[(next() % alphabet.len() as u64) as usize]);
            }
            let s = String::from_utf8_lossy(&bytes).into_owned();
            if let Ok(d) = parse(&s) {
                assert!(d.subject.chars().count() <= MAX_SUBJECT);
                assert!(d.body.len() <= MAX_BODY);
                assert!(!d.subject.chars().any(char::is_control));
                for f in [&d.to, &d.cc, &d.bcc] {
                    assert!(!f.chars().any(char::is_control), "{f:?}");
                }
                let n = [&d.to, &d.cc, &d.bcc]
                    .iter()
                    .filter(|f| !f.is_empty())
                    .map(|f| f.split(", ").count())
                    .sum::<usize>();
                assert!(n <= MAX_RECIPIENTS);
            }
        }
    }
}
