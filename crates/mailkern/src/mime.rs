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
    /// Einzeilige Vorschau des Texts (leer bei verschlüsselten Nachrichten).
    pub preview: String,
    /// PGP/MIME-verschlüsselt (RFC 3156): Inhalt wird nie als Vorschau gezeigt.
    pub encrypted: bool,
    /// Text für den Suchindex (höchstens [`MAX_SEARCH_TEXT`]); leer bei
    /// verschlüsselten Nachrichten.
    pub search_text: String,
    /// Reaktion nach RFC 9078 (#165); nur bei unverschlüsselten Nachrichten.
    pub reaction: Option<crate::reactions::Incoming>,
}

/// Höchstlänge des indizierten Texts je Nachricht in Bytes.
pub const MAX_SEARCH_TEXT: usize = 256 * 1024;

/// Höchstlänge der Vorschauzeile in Zeichen.
pub const MAX_PREVIEW: usize = 200;

#[derive(Clone, Debug, serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentInfo {
    /// Position unter den Anhängen (0, 1, …), nicht vom Absender bestimmt.
    pub index: usize,
    /// Bereinigter Anzeigename; steuert nie einen Dateipfad.
    pub name: String,
    pub mime: String,
    pub size: usize,
    /// Darf im Standardprogramm geöffnet werden (#153, `viewer`).
    pub openable: bool,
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
    /// Es gibt eine HTML-Fassung (abgeschottete Ansicht möglich).
    pub has_html: bool,
    pub attachments: Vec<AttachmentInfo>,
}

pub(crate) fn parse(raw: &[u8]) -> Result<Message<'_>> {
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

fn is_encrypted(m: &Message<'_>) -> bool {
    m.content_type().is_some_and(|ct| {
        ct.ctype().eq_ignore_ascii_case("multipart")
            && ct
                .subtype()
                .is_some_and(|s| s.eq_ignore_ascii_case("encrypted"))
    })
}

/// Einzeilige Vorschau: Steuerzeichen und Zeilenumbrüche fallen weg,
/// Zitatzeilen („> …“) werden übersprungen.
pub fn preview_of(text: &str) -> String {
    let mut out = String::new();
    let mut count = 0;
    for line in text.lines() {
        let l = line.trim();
        if l.is_empty() || l.starts_with('>') {
            continue;
        }
        for word in l.split_whitespace() {
            let w = clean_header(word);
            if w.is_empty() {
                continue;
            }
            if count > 0 {
                out.push(' ');
                count += 1;
            }
            for c in w.chars() {
                if count >= MAX_PREVIEW {
                    out.push('…');
                    return out;
                }
                out.push(c);
                count += 1;
            }
        }
    }
    out
}

/// Kurzfassung aus der Rohnachricht.
pub fn summarize(raw: &[u8]) -> Result<Summary> {
    let m = parse(raw)?;
    let encrypted = is_encrypted(&m);
    let (preview, search_text) = if encrypted {
        (String::new(), String::new())
    } else {
        let body = m.body_text(0).map(|c| c.into_owned()).unwrap_or_default();
        // Höchstens die ersten 4 KB betrachten.
        let cut = body
            .char_indices()
            .nth(4096)
            .map(|(i, _)| i)
            .unwrap_or(body.len());
        let mut end = body.len().min(MAX_SEARCH_TEXT);
        while !body.is_char_boundary(end) {
            end -= 1;
        }
        (preview_of(&body[..cut]), clean_body(&body[..end]).0)
    };
    let reaction = if encrypted {
        None
    } else {
        crate::reactions::incoming(&m)
    };
    Ok(Summary {
        reaction,
        search_text,
        preview,
        encrypted,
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
    let mut attachments: Vec<AttachmentInfo> = m
        .attachments()
        .enumerate()
        .map(|(index, p)| {
            let name = clean_filename(p.attachment_name().unwrap_or(""));
            let mime = mime_of(p);
            AttachmentInfo {
                index,
                openable: crate::viewer::openable(&name, &mime),
                name,
                mime,
                size: p.contents().len(),
            }
        })
        .collect();
    // HTML wird nicht angezeigt (Konzept: reiner Text). Die HTML-Fassung
    // steht als zusätzlicher Anhang bereit, nach den echten Anhängen.
    let has_html = html_part(&m).is_some();
    if let Some(p) = html_part(&m) {
        attachments.push(AttachmentInfo {
            index: attachments.len(),
            name: HTML_ATTACHMENT_NAME.into(),
            mime: "text/html".into(),
            size: p.contents().len(),
            openable: false,
        });
    }
    Ok(View {
        subject: clean_header(m.subject().unwrap_or("")),
        from: addresses(m.from()),
        to: addresses(m.to()),
        cc: addresses(m.cc()),
        date: m.date().map(|d| d.to_timestamp()),
        text,
        truncated,
        from_html,
        has_html,
        attachments,
    })
}

/// Ein Anhang zum Speichern: bereinigter Name, Typ, Inhalt.
#[derive(Clone)]
pub struct Attachment {
    pub name: String,
    pub mime: String,
    pub data: zeroize::Zeroizing<Vec<u8>>,
}

/// Ohne Inhalt (nie Anhangsdaten in Logs oder Fehlermeldungen).
impl std::fmt::Debug for Attachment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Attachment")
            .field("name", &self.name)
            .field("mime", &self.mime)
            .field("size", &self.data.len())
            .finish()
    }
}

/// Name der HTML-Fassung in der Anhangliste.
pub const HTML_ATTACHMENT_NAME: &str = "Nachricht.html";

fn mime_of(p: &mail_parser::MessagePart<'_>) -> String {
    p.content_type()
        .map(|ct| match ct.subtype() {
            Some(sub) => format!("{}/{}", ct.ctype(), sub),
            None => ct.ctype().to_owned(),
        })
        .map(|s| clean_header(&s).to_ascii_lowercase())
        .unwrap_or_else(|| "application/octet-stream".into())
}

/// Der HTML-Textteil der Nachricht (kein HTML-Anhang), falls vorhanden.
fn html_part<'a>(m: &'a Message<'a>) -> Option<&'a mail_parser::MessagePart<'a>> {
    m.html_body
        .iter()
        .filter_map(|&i| m.parts.get(i as usize))
        .find(|p| p.is_text_html())
}

/// HTML-Fassung für die abgeschottete Ansicht: Quelltext und eingebettete
/// Teile mit Content-ID (`cid:`-Bilder). Grenzen: [`MAX_TEXT`] für das HTML,
/// höchstens 100 eingebettete Teile.
pub(crate) struct HtmlSource {
    pub html: String,
    pub cids: std::collections::HashMap<String, Vec<u8>>,
}

pub(crate) fn html_source(raw: &[u8]) -> Result<Option<HtmlSource>> {
    let m = parse(raw)?;
    let Some(p) = html_part(&m) else {
        return Ok(None);
    };
    let html = p.text_contents().unwrap_or_default();
    if html.len() > MAX_TEXT {
        return Err(Error::MessageTooLarge);
    }
    let mut cids = std::collections::HashMap::new();
    for part in m.parts.iter().filter(|x| !x.is_text_html()).take(MAX_PARTS) {
        if let Some(id) = part.content_id() {
            let id = id.trim().trim_start_matches('<').trim_end_matches('>');
            if !id.is_empty() && id.len() <= 256 && cids.len() < 100 {
                cids.insert(id.to_owned(), part.contents().to_vec());
            }
        }
    }
    Ok(Some(HtmlSource {
        html: html.to_owned(),
        cids,
    }))
}

/// Holt Anhang Nummer `index` (wie in [`View::attachments`]); der Index nach
/// den echten Anhängen ist die HTML-Fassung.
pub fn attachment(raw: &[u8], index: usize) -> Result<Attachment> {
    let m = parse(raw)?;
    let real = m.attachment_count();
    if index == real
        && let Some(p) = html_part(&m)
    {
        return Ok(Attachment {
            name: HTML_ATTACHMENT_NAME.into(),
            mime: "text/html".into(),
            data: zeroize::Zeroizing::new(p.contents().to_vec()),
        });
    }
    let p = m.attachments().nth(index).ok_or(Error::NotFound)?;
    Ok(Attachment {
        name: clean_filename(p.attachment_name().unwrap_or("")),
        mime: mime_of(p),
        data: zeroize::Zeroizing::new(p.contents().to_vec()),
    })
}

/// Angaben für eine Antwort. Adressen nur als reine E-Mail-Adressen.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplyInfo {
    /// Antwortadresse (Reply-To, sonst From).
    pub reply_to: Vec<String>,
    /// Weitere Empfänger für „Allen antworten“ (To und Cc).
    pub others: Vec<String>,
    pub subject: String,
    pub message_id: Option<String>,
    pub references: Vec<String>,
    /// Zitierter Text mit „> “.
    pub quote: String,
    pub from: String,
    pub date: Option<i64>,
    /// Originalnachricht war verschlüsselt: Antwort nur verschlüsselt.
    pub encrypted: bool,
}

/// Betreff einer Antwort („Re: …“, ohne Doppelung).
pub fn reply_subject(subject: &str) -> String {
    let subject = clean_header(subject);
    let l = subject.to_lowercase();
    if l.starts_with("re:") || l.starts_with("aw:") {
        subject
    } else {
        format!("Re: {subject}")
    }
}

/// Betreff einer Weiterleitung („WG: …“, ohne Doppelung).
pub fn forward_subject(subject: &str) -> String {
    let subject = clean_header(subject);
    let l = subject.to_lowercase();
    if l.starts_with("wg:") || l.starts_with("fwd:") || l.starts_with("fw:") {
        subject
    } else {
        format!("WG: {subject}")
    }
}

/// Echte Anhänge einer Nachricht (ohne die HTML-Fassung „Nachricht.html“).
pub fn real_attachments(raw: &[u8]) -> Result<Vec<Attachment>> {
    let m = parse(raw)?;
    Ok(m.attachments()
        .take(MAX_PARTS)
        .map(|p| Attachment {
            name: clean_filename(p.attachment_name().unwrap_or("")),
            mime: mime_of(p),
            data: zeroize::Zeroizing::new(p.contents().to_vec()),
        })
        .collect())
}

/// Zitat mit „> “ (höchstens 2000 Zeilen).
pub fn quote(text: &str) -> String {
    text.lines()
        .take(2000)
        .map(|l| format!("> {l}\n"))
        .collect()
}

fn emails(a: Option<&Address<'_>>) -> Vec<String> {
    a.map(|a| {
        a.iter()
            .take(100)
            .filter_map(|x| x.address())
            .map(clean_header)
            .filter(|e| e.contains('@'))
            .collect()
    })
    .unwrap_or_default()
}

pub(crate) fn msg_id(s: &str) -> Option<String> {
    let s = clean_header(s);
    if s.is_empty() || s.len() > 900 || !s.is_ascii() || s.contains(' ') {
        return None;
    }
    Some(if s.starts_with('<') {
        s
    } else {
        format!("<{s}>")
    })
}

/// Höchstzahl an Bezügen je Nachricht für die Konversationsansicht.
pub const MAX_THREAD_REFS: usize = 50;

/// Bezüge einer Nachricht für die Konversationsansicht: Message-IDs aus
/// `References` (älteste zuerst), danach `In-Reply-To`, ohne Dubletten und
/// ohne die eigene Message-ID; höchstens [`MAX_THREAD_REFS`] (die jüngsten).
/// Gelesen werden nur die Kopfzeilen (höchstens 64 KiB).
pub fn thread_refs(raw: &[u8]) -> Vec<String> {
    let head = &raw[..raw.len().min(64 * 1024)];
    let end = head
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|i| i + 4)
        .or_else(|| head.windows(2).position(|w| w == b"\n\n").map(|i| i + 2))
        .unwrap_or(head.len());
    let Some(m) = MessageParser::default().parse_headers(&head[..end]) else {
        return Vec::new();
    };
    let list = |v: &mail_parser::HeaderValue| -> Vec<String> {
        v.as_text_list()
            .map(|l| l.iter().filter_map(|r| msg_id(r)).collect())
            .or_else(|| v.as_text().and_then(msg_id).map(|r| vec![r]))
            .unwrap_or_default()
    };
    let own = m.message_id().and_then(msg_id);
    let mut out: Vec<String> = Vec::new();
    for id in list(m.references())
        .into_iter()
        .chain(list(m.in_reply_to()))
    {
        if Some(&id) != own.as_ref() && !out.contains(&id) {
            out.push(id);
        }
    }
    if out.len() > MAX_THREAD_REFS {
        out.drain(..out.len() - MAX_THREAD_REFS);
    }
    out
}

pub fn reply_info(raw: &[u8]) -> Result<ReplyInfo> {
    let m = parse(raw)?;
    let mut reply_to = emails(m.reply_to());
    if reply_to.is_empty() {
        reply_to = emails(m.from());
    }
    let mut others = emails(m.to());
    others.extend(emails(m.cc()));
    let subject = reply_subject(m.subject().unwrap_or(""));
    let message_id = m.message_id().and_then(msg_id);
    let mut references: Vec<String> = m
        .references()
        .as_text_list()
        .map(|l| l.iter().filter_map(|r| msg_id(r)).collect())
        .or_else(|| m.references().as_text().and_then(msg_id).map(|r| vec![r]))
        .unwrap_or_default();
    if let Some(id) = &message_id {
        references.push(id.clone());
    }
    references.truncate(50);
    let body = m.body_text(0).map(|c| c.into_owned()).unwrap_or_default();
    let (text, _) = clean_body(&body);
    let quote = quote(&text);
    Ok(ReplyInfo {
        reply_to,
        others,
        subject,
        message_id,
        references,
        quote,
        from: addresses(m.from()),
        date: m.date().map(|d| d.to_timestamp()),
        encrypted: false,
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
pub(crate) fn is_bidi_control(c: char) -> bool {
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
    fn anhang_holen() {
        let raw = b"From: a@example.org\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"g\"\r\n\r\n--g\r\nContent-Type: text/plain\r\n\r\nText\r\n--g\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; filename=\"../../x.pdf\"\r\nContent-Transfer-Encoding: base64\r\n\r\nSGFsbG8=\r\n--g--\r\n";
        let a = attachment(raw, 0).unwrap();
        assert_eq!(a.name, "_.._x.pdf");
        assert_eq!(&a.data[..], b"Hallo");
        assert!(matches!(attachment(raw, 1), Err(Error::NotFound)));
    }

    #[test]
    fn antwortangaben() {
        let raw = b"From: Alice <alice@example.org>\r\nReply-To: liste@example.org\r\nTo: bob@example.org, carol@example.org\r\nCc: dave@example.org\r\nSubject: Frage\r\nMessage-ID: <2@example.org>\r\nReferences: <1@example.org>\r\n\r\nZeile 1\r\nZeile 2\r\n";
        let r = reply_info(raw).unwrap();
        assert_eq!(r.reply_to, vec!["liste@example.org"]);
        assert_eq!(
            r.others,
            vec!["bob@example.org", "carol@example.org", "dave@example.org"]
        );
        assert_eq!(r.subject, "Re: Frage");
        assert_eq!(r.message_id.as_deref(), Some("<2@example.org>"));
        assert_eq!(r.references, vec!["<1@example.org>", "<2@example.org>"]);
        assert_eq!(r.quote, "> Zeile 1\n> Zeile 2\n");
        let r2 = reply_info(b"From: a@example.org\r\nSubject: Re: x\r\n\r\ny").unwrap();
        assert_eq!(r2.subject, "Re: x");
        assert_eq!(r2.reply_to, vec!["a@example.org"]);
    }

    #[test]
    fn vorschau_einzeilig_ohne_zitat() {
        let raw = b"From: a@example.org\r\nSubject: V\r\n\r\nHallo Alice,\r\n\r\n> altes Zitat\r\nzweite\tZeile\xe2\x80\xae hier\r\n";
        let s = summarize(raw).unwrap();
        assert_eq!(s.preview, "Hallo Alice, zweite Zeile hier");
        assert!(!s.encrypted);
        let lang = format!("Subject: x\r\n\r\n{}", "wort ".repeat(200));
        let s = summarize(lang.as_bytes()).unwrap();
        assert!(s.preview.chars().count() <= MAX_PREVIEW + 1);
        assert!(s.preview.ends_with('…'));
    }

    #[test]
    fn verschluesselt_ohne_vorschau() {
        let raw = b"From: a@example.org\r\nSubject: [...]\r\nMIME-Version: 1.0\r\nContent-Type: multipart/encrypted; protocol=\"application/pgp-encrypted\"; boundary=\"b\"\r\n\r\n--b\r\nContent-Type: application/pgp-encrypted\r\n\r\nVersion: 1\r\n--b\r\nContent-Type: application/octet-stream\r\n\r\n-----BEGIN PGP MESSAGE-----\r\nGEHEIM\r\n-----END PGP MESSAGE-----\r\n--b--\r\n";
        let s = summarize(raw).unwrap();
        assert!(s.encrypted);
        assert_eq!(s.preview, "");
    }

    #[test]
    fn html_fassung_als_anhang() {
        let raw = b"From: a@example.org\r\nSubject: H\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"m\"\r\n\r\n--m\r\nContent-Type: multipart/alternative; boundary=\"a\"\r\n\r\n--a\r\nContent-Type: text/plain\r\n\r\nText\r\n--a\r\nContent-Type: text/html\r\n\r\n<p>Text</p><img src=\"https://tracker.example.org/p.gif\">\r\n--a--\r\n--m\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; filename=\"r.pdf\"\r\n\r\nPDF\r\n--m--\r\n";
        let v = view(raw).unwrap();
        assert_eq!(v.text.trim(), "Text");
        assert_eq!(v.attachments.len(), 2);
        assert_eq!(v.attachments[0].name, "r.pdf");
        assert_eq!(v.attachments[1].name, HTML_ATTACHMENT_NAME);
        assert_eq!(v.attachments[1].mime, "text/html");
        let h = attachment(raw, 1).unwrap();
        assert!(h.data.starts_with(b"<p>Text</p>"));
        assert_eq!(&attachment(raw, 0).unwrap().data[..], b"PDF");
        assert!(matches!(attachment(raw, 2), Err(Error::NotFound)));
        // Ohne HTML-Teil kein zusätzlicher Eintrag.
        assert!(view(EINFACH).unwrap().attachments.is_empty());
        assert!(matches!(attachment(EINFACH, 0), Err(Error::NotFound)));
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
