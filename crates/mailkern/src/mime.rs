//! Einlesen fremder Nachrichten unter festen Grenzen.
//!
//! Vertrauensgrenze: Alles in einer Nachricht ist fremde Eingabe. Die
//! Nachricht wird nur gelesen, nie ausgeführt; HTML wird zu reinem Text.
//! Grenzen: Größe der Rohnachricht, Anzahl der Teile, Länge von Kopfzeilen
//! und Text. Steuer- und Bidi-Zeichen werden aus Kopfzeilen und Dateinamen
//! entfernt, damit sie Anzeige und Dateinamen nicht verfälschen.

use mail_parser::{Address, Message, MessageParser, MimeHeaders};

use crate::error::{Error, Result};

/// Größte Rohnachricht, die gespeichert und geparst wird.
pub const MAX_MESSAGE: usize = 25 * 1024 * 1024;
/// Höchstzahl an MIME-Teilen; darüber gilt die Nachricht als nicht lesbar.
pub const MAX_PARTS: usize = 1000;
/// Höchstlänge einer Kopfzeile in Zeichen.
pub const MAX_HEADER_CHARS: usize = 1000;
/// Höchstlänge des angezeigten Texts in Bytes.
pub const MAX_TEXT: usize = 2 * 1024 * 1024;

/// Kurzfassung für Listen.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub subject: String,
    pub from: String,
    pub to: String,
    pub date: Option<i64>,
    pub message_id: Option<String>,
    pub has_attachments: bool,
}

#[derive(Clone, Debug, serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentInfo {
    /// Position unter den Anhängen (0, 1, …), nicht vom Absender bestimmt.
    pub index: usize,
    /// Bereinigter Anzeigename; steuert nie einen Dateipfad.
    pub name: String,
    pub mime: String,
    pub size: usize,
}

/// Lesefassung: nur reiner Text.
#[derive(Clone, Debug, serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct View {
    pub subject: String,
    pub from: String,
    pub to: String,
    pub cc: String,
    pub date: Option<i64>,
    pub text: String,
    /// Text wurde gekürzt.
    pub truncated: bool,
    /// Der Text stammt aus einem HTML-Teil (umgewandelt, nichts ausgeführt).
    pub from_html: bool,
    pub attachments: Vec<AttachmentInfo>,
}

fn parse(raw: &[u8]) -> Result<Message<'_>> {
    if raw.len() > MAX_MESSAGE {
        return Err(Error::MessageTooLarge);
    }
    let msg = MessageParser::default()
        .parse(raw)
        .ok_or(Error::Unparsable)?;
    if msg.parts.len() > MAX_PARTS {
        return Err(Error::Unparsable);
    }
    Ok(msg)
}

/// Kurzfassung aus der Rohnachricht.
pub fn summarize(raw: &[u8]) -> Result<Summary> {
    let m = parse(raw)?;
    Ok(Summary {
        subject: clean_header(m.subject().unwrap_or("")),
        from: addresses(m.from()),
        to: addresses(m.to()),
        date: m.date().map(|d| d.to_timestamp()),
        message_id: m.message_id().map(clean_header).filter(|s| !s.is_empty()),
        has_attachments: m.attachment_count() > 0,
    })
}

/// Lesefassung aus der Rohnachricht.
pub fn view(raw: &[u8]) -> Result<View> {
    let m = parse(raw)?;
    // mail-parser verweist für den Text auf den HTML-Teil, wenn es keinen
    // Textteil gibt; dann wird HTML in reinen Text umgewandelt.
    let from_html = m
        .text_body
        .first()
        .and_then(|&i| m.parts.get(i as usize))
        .is_some_and(|p| p.is_text_html());
    let body = m.body_text(0).map(|c| c.into_owned()).unwrap_or_default();
    let (text, truncated) = clean_body(&body);
    let attachments = m
        .attachments()
        .enumerate()
        .map(|(index, p)| AttachmentInfo {
            index,
            name: clean_filename(p.attachment_name().unwrap_or("")),
            mime: p
                .content_type()
                .map(|ct| match ct.subtype() {
                    Some(sub) => format!("{}/{}", ct.ctype(), sub),
                    None => ct.ctype().to_owned(),
                })
                .map(|s| clean_header(&s).to_ascii_lowercase())
                .unwrap_or_else(|| "application/octet-stream".into()),
            size: p.contents().len(),
        })
        .collect();
    Ok(View {
        subject: clean_header(m.subject().unwrap_or("")),
        from: addresses(m.from()),
        to: addresses(m.to()),
        cc: addresses(m.cc()),
        date: m.date().map(|d| d.to_timestamp()),
        text,
        truncated,
        from_html,
        attachments,
    })
}

fn addresses(a: Option<&Address<'_>>) -> String {
    let Some(a) = a else { return String::new() };
    let list: Vec<String> = a
        .iter()
        .take(100)
        .map(|addr| match (addr.name(), addr.address()) {
            (Some(n), Some(e)) => format!("{} <{}>", n, e),
            (None, Some(e)) => e.to_owned(),
            (Some(n), None) => n.to_owned(),
            (None, None) => String::new(),
        })
        .filter(|s| !s.is_empty())
        .collect();
    clean_header(&list.join(", "))
}

/// Unicode-Steuerzeichen für die Schreibrichtung (Bidi). Sie können z. B.
/// „rechnung<U+202E>fdp.exe“ als „rechnungexe.pdf“ erscheinen lassen.
fn is_bidi_control(c: char) -> bool {
    matches!(
        c,
        '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{061C}'
    )
}

/// Kopfzeile für die Anzeige: einzeilig, ohne Steuer-/Bidi-Zeichen, gekürzt.
pub fn clean_header(s: &str) -> String {
    let mut out = String::with_capacity(s.len().min(MAX_HEADER_CHARS));
    let mut count = 0;
    let mut last_space = false;
    for c in s.chars() {
        let c = if c.is_control() || c.is_whitespace() {
            ' '
        } else {
            c
        };
        if is_bidi_control(c) || c == '\u{FEFF}' {
            continue;
        }
        if c == ' ' {
            if last_space {
                continue;
            }
            last_space = true;
        } else {
            last_space = false;
        }
        if count >= MAX_HEADER_CHARS {
            out.push('…');
            break;
        }
        out.push(c);
        count += 1;
    }
    out.trim().to_owned()
}

/// Dateiname nur zur Anzeige. Pfadtrenner werden ersetzt.
pub fn clean_filename(s: &str) -> String {
    let base = clean_header(s)
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c => c,
        })
        .collect::<String>();
    let base = base.trim_matches(|c| c == '.' || c == ' ').to_owned();
    if base.is_empty() {
        "Anhang".into()
    } else {
        base.chars().take(200).collect()
    }
}

/// Textkörper: Zeilenumbrüche und Tabs bleiben, sonstige Steuer- und
/// Bidi-Zeichen fallen weg; Länge begrenzt.
fn clean_body(s: &str) -> (String, bool) {
    let mut out = String::with_capacity(s.len().min(MAX_TEXT));
    for c in s.chars() {
        if out.len() + c.len_utf8() > MAX_TEXT {
            return (out, true);
        }
        match c {
            '\n' | '\t' => out.push(c),
            '\r' => {}
            c if c.is_control() || is_bidi_control(c) => {}
            c => out.push(c),
        }
    }
    (out, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    const EINFACH: &[u8] = b"From: Alice <alice@example.org>\r\nTo: bob@example.org\r\nSubject: Hallo\r\nDate: Wed, 02 Dec 2026 10:00:00 +0000\r\nMessage-ID: <1@example.org>\r\n\r\nGuten Tag.\r\n";

    #[test]
    fn einfache_nachricht() {
        let s = summarize(EINFACH).unwrap();
        assert_eq!(s.subject, "Hallo");
        assert_eq!(s.from, "Alice <alice@example.org>");
        assert_eq!(s.to, "bob@example.org");
        assert!(s.date.is_some());
        let v = view(EINFACH).unwrap();
        assert_eq!(v.text.trim(), "Guten Tag.");
        assert!(!v.from_html);
    }

    #[test]
    fn html_wird_zu_text_ohne_skript_und_bild() {
        let raw = b"From: a@example.org\r\nSubject: H\r\nContent-Type: text/html\r\n\r\n<html><body><p>Sichtbar</p><script>alert(1)</script><img src=\"https://tracker.example.org/p.gif\"></body></html>\r\n";
        let v = view(raw).unwrap();
        assert!(v.from_html);
        assert!(v.text.contains("Sichtbar"));
        assert!(!v.text.contains("<script"));
        assert!(!v.text.contains("<img"));
    }

    #[test]
    fn bidi_und_steuerzeichen_entfernt() {
        assert_eq!(clean_header("rechnung\u{202E}fdp.exe"), "rechnungfdp.exe");
        assert_eq!(
            clean_header("Zeile1\r\nBcc: x@example.org"),
            "Zeile1 Bcc: x@example.org"
        );
        assert_eq!(clean_filename("../../etc/passwd"), "_.._etc_passwd");
        assert_eq!(clean_filename("..\\..\\boot.ini"), "_.._boot.ini");
        assert_eq!(clean_filename(""), "Anhang");
        assert_eq!(clean_filename("..."), "Anhang");
        assert_eq!(clean_filename("C:\\Windows\\x.dll"), "C__Windows_x.dll");
    }

    #[test]
    fn zu_grosse_nachricht_abgelehnt() {
        let raw = vec![b'a'; MAX_MESSAGE + 1];
        assert!(matches!(summarize(&raw), Err(Error::MessageTooLarge)));
    }

    #[test]
    fn lange_kopfzeile_gekuerzt() {
        let raw = format!("Subject: {}\r\n\r\nx", "a".repeat(10_000));
        let s = summarize(raw.as_bytes()).unwrap();
        assert!(s.subject.chars().count() <= MAX_HEADER_CHARS + 1);
    }

    #[test]
    fn anhaenge_werden_gelistet() {
        let raw = b"From: a@example.org\r\nSubject: A\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"g\"\r\n\r\n--g\r\nContent-Type: text/plain\r\n\r\nText\r\n--g\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; filename=\"../rechnung\xe2\x80\xaefdp.exe\"\r\nContent-Transfer-Encoding: base64\r\n\r\nSGFsbG8=\r\n--g--\r\n";
        let v = view(raw).unwrap();
        assert_eq!(v.attachments.len(), 1);
        let a = &v.attachments[0];
        assert_eq!(a.index, 0);
        assert_eq!(a.name, "_rechnungfdp.exe");
        assert_eq!(a.mime, "application/pdf");
        assert_eq!(a.size, 5);
        assert!(summarize(raw).unwrap().has_attachments);
    }
}
