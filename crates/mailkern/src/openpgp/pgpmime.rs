//! PGP/MIME (RFC 3156) beim Lesen und Header-Schutz (RFC 9788).
//!
//! - `multipart/encrypted`: entschlüsseln; der Klartext ist wieder ein
//!   MIME-Teil (ggf. selbst `multipart/signed`).
//! - `multipart/signed`: Die signierten Bytes sind der erste Teil exakt wie
//!   übertragen (Kopfzeilen bis vor das CRLF vor der Grenze), nicht eine
//!   neu erzeugte Fassung.
//! - Inline-PGP (Stufe 2): Ein verschlüsselter Block im Text wird
//!   entschlüsselt, eine Klartextsignatur geprüft. Angezeigt wird nur der
//!   geschützte Inhalt; Text außerhalb des Blocks (ungeschützt, ggf.
//!   untergeschoben) wird nicht mit angezeigt, sondern gemeldet.
//!
//! Die Anzeige erhält nur reinen Text (siehe [`crate::mime`]); der
//! Kryptostatus wird getrennt geliefert und außerhalb des Inhalts gezeichnet.

use mail_parser::{MessageParser, MimeHeaders};
use sequoia_openpgp::Cert;
use serde::Serialize;
use zeroize::Zeroizing;

use super::message::{self, Signature};
use crate::error::{Error, Result};
use crate::mime::{self, View};

/// Kryptostatus einer Nachricht (für die Statuszeile der App).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Crypto {
    pub encrypted: bool,
    /// Entschlüsselung fehlgeschlagen: Grund. Dann wird kein Inhalt gezeigt.
    pub decrypt_error: Option<String>,
    pub signatures: Vec<Signature>,
    /// Betreff stammt aus dem verschlüsselten Teil (geschützte Kopfzeilen).
    pub protected_subject: bool,
    /// Nachricht enthält Inline-PGP (verschlüsselter Block oder
    /// Klartextsignatur im Text).
    pub inline_pgp: bool,
    /// Inline-PGP: Es gab Text außerhalb des geschützten Blocks; er wird
    /// nicht angezeigt.
    pub inline_outside: bool,
}

/// Geöffnete Nachricht: Ansicht, Kryptostatus und der MIME-Inhalt, aus dem
/// Text und Anhänge stammen (bei verschlüsselten Nachrichten der Klartext,
/// nur im Arbeitsspeicher).
pub struct Opened {
    pub view: View,
    pub crypto: Crypto,
    pub content: Zeroizing<Vec<u8>>,
}

enum Kind {
    Plain,
    Encrypted(Zeroizing<Vec<u8>>),
    Signed { signed: Vec<u8>, signature: Vec<u8> },
}

fn content_type(raw: &[u8]) -> Option<(String, Option<String>, Option<String>)> {
    let m = MessageParser::default().parse_headers(raw)?;
    let ct = m.content_type()?;
    let full = match ct.subtype() {
        Some(s) => format!("{}/{}", ct.ctype(), s).to_ascii_lowercase(),
        None => ct.ctype().to_ascii_lowercase(),
    };
    Some((
        full,
        ct.attribute("protocol").map(|s| s.to_ascii_lowercase()),
        ct.attribute("boundary").map(str::to_owned),
    ))
}

fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() || from > hay.len() {
        return None;
    }
    hay[from..]
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|p| p + from)
}

/// Teile einer multipart-Nachricht als Rohbytes, exakt wie übertragen.
fn raw_parts(raw: &[u8], boundary: &str) -> Option<Vec<Vec<u8>>> {
    if boundary.is_empty() || boundary.len() > 200 {
        return None;
    }
    let delim = format!("--{boundary}");
    // Beginn: Grenze am Zeilenanfang.
    let first = if raw.starts_with(delim.as_bytes()) {
        0
    } else {
        find(raw, format!("\n{delim}").as_bytes(), 0)? + 1
    };
    let mut parts = Vec::new();
    let mut pos = first;
    loop {
        let line_end = find(raw, b"\n", pos)? + 1;
        let after = &raw[pos + delim.len()..line_end];
        if after.starts_with(b"--") {
            break; // Abschlussgrenze
        }
        let next = find(raw, format!("\n{delim}").as_bytes(), line_end)?;
        // Inhalt endet vor dem Zeilenumbruch, der zur Grenze gehört.
        let end = if next > line_end && raw[next - 1] == b'\r' {
            next - 1
        } else {
            next
        };
        parts.push(raw[line_end..end.max(line_end)].to_vec());
        pos = next + 1;
        if parts.len() > 10 {
            return None;
        }
    }
    Some(parts)
}

fn body_of(entity: &[u8]) -> Option<Vec<u8>> {
    let m = MessageParser::default().parse(entity)?;
    let p = m.parts.first()?;
    Some(p.contents().to_vec())
}

fn classify(raw: &[u8]) -> Kind {
    let Some((ct, protocol, boundary)) = content_type(raw) else {
        return Kind::Plain;
    };
    let Some(boundary) = boundary else {
        return Kind::Plain;
    };
    match (ct.as_str(), protocol.as_deref()) {
        ("multipart/encrypted", Some("application/pgp-encrypted")) => {
            let parts = raw_parts(raw, &boundary).unwrap_or_default();
            // Zweiter Teil: application/octet-stream mit der OpenPGP-Nachricht.
            match parts.get(1).and_then(|p| body_of(p)) {
                Some(b) => Kind::Encrypted(Zeroizing::new(b)),
                None => Kind::Encrypted(Zeroizing::new(Vec::new())),
            }
        }
        ("multipart/signed", Some("application/pgp-signature")) => {
            let parts = raw_parts(raw, &boundary).unwrap_or_default();
            match (parts.first(), parts.get(1).and_then(|p| body_of(p))) {
                (Some(signed), Some(signature)) => Kind::Signed {
                    signed: signed.clone(),
                    signature,
                },
                _ => Kind::Plain,
            }
        }
        _ => Kind::Plain,
    }
}

/// CRLF-Normalform (RFC 3156 verlangt sie für signierte Teile).
fn crlf(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + data.len() / 40);
    let mut prev = 0u8;
    for &b in data {
        if b == b'\n' && prev != b'\r' {
            out.push(b'\r');
        }
        out.push(b);
        prev = b;
    }
    out
}

fn verify(signed: &[u8], signature: &[u8], publics: &[Cert]) -> Vec<Signature> {
    let sigs = message::verify_detached(signed, signature, publics);
    let good = sigs.iter().any(|s| matches!(s, Signature::Good { .. }));
    if good || !signed.contains(&b'\n') {
        return sigs;
    }
    // Manche Wege liefern LF statt CRLF; die Signatur gilt der CRLF-Form.
    let alt = message::verify_detached(&crlf(signed), signature, publics);
    if alt.iter().any(|s| matches!(s, Signature::Good { .. })) {
        alt
    } else {
        sigs
    }
}

fn sender(view: &View) -> Option<String> {
    let f = &view.from;
    let addr = match (f.rfind('<'), f.rfind('>')) {
        (Some(a), Some(b)) if b > a => &f[a + 1..b],
        _ => f.as_str(),
    };
    super::keys::email_of(addr)
}

/// Öffnet eine Nachricht: entschlüsselt (mit den Schlüsseln des Kontos),
/// prüft Signaturen und liefert die Ansicht mit getrenntem Kryptostatus.
pub fn open(raw: &[u8], secrets: &[Cert], publics: &[Cert]) -> Result<Opened> {
    let outer = mime::view(raw)?;
    let mut crypto = Crypto::default();

    let (content, inner_signed) = match classify(raw) {
        Kind::Plain => {
            return Ok(open_inline(raw, outer, crypto, secrets, publics));
        }
        Kind::Signed { signed, signature } => {
            crypto.signatures = verify(&signed, &signature, publics);
            (Zeroizing::new(signed), true)
        }
        Kind::Encrypted(ct) => {
            crypto.encrypted = true;
            match message::decrypt(&ct, secrets, publics) {
                Ok(d) => {
                    crypto.signatures = d.signatures;
                    (d.plaintext, false)
                }
                Err(e) => {
                    crypto.decrypt_error = Some(match e {
                        Error::NoSecretKey => "Kein passender privater Schlüssel für dieses Konto.".into(),
                        Error::MessageTooLarge => "Die entschlüsselte Nachricht ist zu groß.".into(),
                        _ => "Die Nachricht ist beschädigt oder wurde verändert. Es wird nichts angezeigt.".into(),
                    });
                    let view = View {
                        text: String::new(),
                        attachments: Vec::new(),
                        truncated: false,
                        from_html: false,
                        has_html: false,
                        ..outer
                    };
                    return Ok(Opened {
                        view,
                        crypto,
                        content: Zeroizing::new(Vec::new()),
                    });
                }
            }
        }
    };

    // Verschlüsselt und darin signiert nach RFC 3156 Abschn. 6.1.
    let content = if !inner_signed {
        match classify(&content) {
            Kind::Signed { signed, signature } => {
                crypto
                    .signatures
                    .extend(verify(&signed, &signature, publics));
                Zeroizing::new(signed)
            }
            _ => content,
        }
    } else {
        content
    };

    let inner = mime::view(&content)?;
    let protected = !inner.subject.is_empty();
    crypto.protected_subject = crypto.encrypted && protected;
    message::match_sender(&mut crypto.signatures, sender(&outer).as_deref(), publics);
    let view = View {
        subject: if crypto.encrypted && protected {
            inner.subject
        } else {
            outer.subject
        },
        from: outer.from,
        to: outer.to,
        cc: outer.cc,
        date: outer.date,
        text: inner.text,
        truncated: inner.truncated,
        from_html: inner.from_html,
        has_html: inner.has_html,
        attachments: inner.attachments,
    };
    Ok(Opened {
        view,
        crypto,
        content,
    })
}

/// Erster vollständiger ASCII-Armor-Block der Art `label` im Text:
/// (Anfang, Ende) als Byte-Positionen.
fn armored_block(text: &str, label: &str) -> Option<(usize, usize)> {
    let begin = format!("-----BEGIN PGP {label}-----");
    let end = match label {
        "SIGNED MESSAGE" => "-----END PGP SIGNATURE-----".to_owned(),
        _ => format!("-----END PGP {label}-----"),
    };
    let a = text.find(&begin)?;
    // Nur am Zeilenanfang (kein eingebettetes Zitat „> -----BEGIN …“).
    if a > 0 && !text[..a].ends_with('\n') {
        return None;
    }
    let b = a + text[a..].find(&end)? + end.len();
    Some((a, b))
}

fn outside(text: &str, (a, b): (usize, usize)) -> bool {
    !text[..a].trim().is_empty() || !text[b..].trim().is_empty()
}

fn lossy_text(b: &[u8]) -> String {
    let s = String::from_utf8_lossy(b);
    let s: String = s.replace("\r\n", "\n");
    if s.len() > mime::MAX_TEXT {
        let mut cut = mime::MAX_TEXT;
        while !s.is_char_boundary(cut) {
            cut -= 1;
        }
        s[..cut].to_owned()
    } else {
        s
    }
}

/// Inline-PGP in einer sonst unverschlüsselten Nachricht.
fn open_inline(
    raw: &[u8],
    outer: View,
    mut crypto: Crypto,
    secrets: &[Cert],
    publics: &[Cert],
) -> Opened {
    let text = outer.text.clone();
    let content = Zeroizing::new(raw.to_vec());
    if let Some(block) = armored_block(&text, "MESSAGE") {
        crypto.inline_pgp = true;
        crypto.encrypted = true;
        crypto.inline_outside = outside(&text, block);
        return match message::decrypt(&text.as_bytes()[block.0..block.1], secrets, publics) {
            Ok(d) => {
                crypto.signatures = d.signatures;
                message::match_sender(&mut crypto.signatures, sender(&outer).as_deref(), publics);
                let view = View {
                    text: lossy_text(&d.plaintext),
                    truncated: d.plaintext.len() > mime::MAX_TEXT,
                    from_html: false,
                    has_html: false,
                    ..outer
                };
                Opened {
                    view,
                    crypto,
                    content,
                }
            }
            Err(e) => {
                crypto.decrypt_error = Some(match e {
                    Error::NoSecretKey => "Kein passender privater Schlüssel für dieses Konto.".into(),
                    Error::MessageTooLarge => "Die entschlüsselte Nachricht ist zu groß.".into(),
                    _ => "Die Nachricht ist beschädigt oder wurde verändert. Es wird nichts angezeigt.".into(),
                });
                let view = View {
                    text: String::new(),
                    attachments: Vec::new(),
                    truncated: false,
                    from_html: false,
                    has_html: false,
                    ..outer
                };
                Opened {
                    view,
                    crypto,
                    content: Zeroizing::new(Vec::new()),
                }
            }
        };
    }
    if let Some(block) = armored_block(&text, "SIGNED MESSAGE") {
        crypto.inline_pgp = true;
        crypto.inline_outside = outside(&text, block);
        let (signed, mut sigs) =
            message::verify_cleartext(&text.as_bytes()[block.0..block.1], publics);
        message::match_sender(&mut sigs, sender(&outer).as_deref(), publics);
        crypto.signatures = sigs;
        let view = match signed {
            // Nur der signierte Text, nicht was davor oder danach steht.
            Some(t) => View {
                text: lossy_text(&t),
                has_html: false,
                ..outer
            },
            None => outer,
        };
        return Opened {
            view,
            crypto,
            content,
        };
    }
    Opened {
        view: outer,
        crypto,
        content,
    }
}

/// Ist die Nachricht nach RFC 3156 verschlüsselt? (Ohne Entschlüsseln.)
pub fn is_encrypted(raw: &[u8]) -> bool {
    matches!(
        content_type(raw),
        Some((ct, Some(p), _)) if ct == "multipart/encrypted" && p == "application/pgp-encrypted"
    )
}

/// Angaben für eine Antwort. Betreff und Zitat stammen aus dem geöffneten
/// (ggf. entschlüsselten) Inhalt, nie aus dem Geheimtext. Lässt sich eine
/// verschlüsselte Nachricht nicht entschlüsseln, gibt es keine Antwortvorlage.
pub fn reply_info(raw: &[u8], secrets: &[Cert], publics: &[Cert]) -> Result<mime::ReplyInfo> {
    let opened = open(raw, secrets, publics)?;
    if opened.crypto.decrypt_error.is_some() {
        return Err(Error::Decryption);
    }
    let mut info = mime::reply_info(raw)?;
    info.subject = mime::reply_subject(&opened.view.subject);
    info.quote = mime::quote(&opened.view.text);
    info.encrypted = opened.crypto.encrypted || is_encrypted(raw);
    Ok(info)
}

/// Vorlage zum Weiterleiten. Wie bei Antworten stammen Betreff, Kopfangaben
/// und Text aus dem geöffneten (ggf. entschlüsselten) Inhalt. Das Zitat
/// beginnt mit Absender, Datum, Empfängern und Betreff der Originalnachricht.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForwardInfo {
    pub subject: String,
    /// Zitierter Text mit „> “ (Kopfangaben und Inhalt).
    pub quote: String,
    pub from: String,
    /// Originalnachricht war verschlüsselt: Weiterleitung nur verschlüsselt.
    pub encrypted: bool,
    /// Anhänge der Originalnachricht (werden beim Senden vom Kern beigefügt).
    pub attachments: Vec<mime::AttachmentInfo>,
}

pub fn forward_info(raw: &[u8], secrets: &[Cert], publics: &[Cert]) -> Result<ForwardInfo> {
    let opened = open(raw, secrets, publics)?;
    if opened.crypto.decrypt_error.is_some() {
        return Err(Error::Decryption);
    }
    let v = &opened.view;
    let mut head = format!("Von: {}\n", v.from);
    if let Some(d) = v.date {
        let when = jiff::Timestamp::from_second(d)
            .map(|t| {
                crate::dav::ical::system_zone()
                    .to_datetime(t)
                    .strftime("%d.%m.%Y %H:%M")
                    .to_string()
            })
            .unwrap_or_default();
        head.push_str(&format!("Datum: {when}\n"));
    }
    if !v.to.is_empty() {
        head.push_str(&format!("An: {}\n", v.to));
    }
    if !v.cc.is_empty() {
        head.push_str(&format!("Cc: {}\n", v.cc));
    }
    head.push_str(&format!("Betreff: {}\n\n", v.subject));
    let attachments = mime::real_attachments(&opened.content)?
        .iter()
        .enumerate()
        .map(|(index, a)| mime::AttachmentInfo {
            index,
            name: a.name.clone(),
            mime: a.mime.clone(),
            size: a.data.len(),
            openable: crate::viewer::openable(&a.name, &a.mime),
        })
        .collect();
    Ok(ForwardInfo {
        subject: mime::forward_subject(&v.subject),
        quote: mime::quote(&format!("{head}{}", v.text)),
        from: v.from.clone(),
        encrypted: opened.crypto.encrypted || is_encrypted(raw),
        attachments,
    })
}

/// Anhänge der Originalnachricht für eine Weiterleitung (Klartext nur im
/// Arbeitsspeicher). Nicht entschlüsselbar: Fehler, nichts wird gesendet.
pub fn forward_attachments(
    raw: &[u8],
    secrets: &[Cert],
    publics: &[Cert],
) -> Result<Vec<mime::Attachment>> {
    let opened = open(raw, secrets, publics)?;
    if opened.crypto.decrypt_error.is_some() {
        return Err(Error::Decryption);
    }
    mime::real_attachments(&opened.content)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn teile_exakt() {
        let raw = b"Content-Type: multipart/signed; boundary=\"b\"; protocol=\"application/pgp-signature\"\r\n\r\nVorspann\r\n--b\r\nContent-Type: text/plain\r\n\r\nHallo\r\n--b\r\nContent-Type: application/pgp-signature\r\n\r\nSIG\r\n--b--\r\n";
        let p = raw_parts(raw, "b").unwrap();
        assert_eq!(p.len(), 2);
        assert_eq!(p[0], b"Content-Type: text/plain\r\n\r\nHallo");
        assert_eq!(body_of(&p[1]).unwrap(), b"SIG");
    }

    #[test]
    fn fehlerhafte_grenzen() {
        assert!(raw_parts(b"ohne", "b").is_none());
        assert!(raw_parts(b"--b\r\nx", "b").is_none());
        assert!(raw_parts(b"x", "").is_none());
    }

    #[test]
    fn crlf_normalform() {
        assert_eq!(crlf(b"a\nb\r\nc"), b"a\r\nb\r\nc");
    }
}
