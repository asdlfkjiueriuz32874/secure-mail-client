//! PGP/MIME beim Senden (RFC 3156) mit Header-Schutz (RFC 9788).
//!
//! Ausgangspunkt ist die fertige Klartextnachricht (`text/plain`,
//! quoted-printable, CRLF). Daraus entsteht der kryptografische Inhalt:
//! dieselben Kopfzeilen plus `Content-Type: …; hp="cipher"` bzw. `hp="clear"`.
//! Mehrteilige Nachrichten (`multipart/alternative` mit Text- und
//! Kalender- bzw. HTML-Teil, alle quoted-printable) behalten ihren
//! `Content-Type` samt Grenze; nur `hp` kommt hinzu. Verfahren, Schlüssel
//! und Signatur bleiben unverändert.
//!
//! - Verschlüsselt: Der echte Betreff steht immer im verschlüsselten Teil.
//!   Außen steht er ebenfalls, außer `hide_subject` ist gesetzt (Einstellung
//!   des Kontos), dann nur `[...]`. `HP-Outer` hält fest, was außen sichtbar
//!   ist. Signiert wird innerhalb der Verschlüsselung (RFC 3156 Abschn. 6.2).
//! - Nur signiert: `multipart/signed`; signiert werden genau die Bytes des
//!   ersten Teils, wie sie übertragen werden (7 bit, CRLF).

use sequoia_openpgp::Cert;

use super::message;
use crate::error::{Error, Result};

/// Äußerer Betreff verschlüsselter Nachrichten (RFC 9788, `hcp_baseline`).
pub const OBSCURED_SUBJECT: &str = "[...]";
/// Hash der Signaturen; passt zu `micalg`.
pub const MICALG: &str = "pgp-sha512";

/// Kopfzeilen (je Feld inkl. Folgezeilen, ohne abschließendes CRLF) und
/// Inhalt einer Nachricht.
struct Entity {
    fields: Vec<String>,
    body: Vec<u8>,
}

fn field_name(f: &str) -> String {
    f.split(':')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
}

/// Zerlegt eine von lettre erzeugte Nachricht (ASCII-Kopf, CRLF).
fn split(full: &[u8]) -> Result<Entity> {
    let pos = full
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or(Error::Encryption)?;
    let head = std::str::from_utf8(&full[..pos]).map_err(|_| Error::Encryption)?;
    if !head.is_ascii() {
        return Err(Error::Encryption);
    }
    let mut fields: Vec<String> = Vec::new();
    for line in head.split("\r\n") {
        if line.starts_with([' ', '\t']) {
            let last = fields.last_mut().ok_or(Error::Encryption)?;
            last.push_str("\r\n");
            last.push_str(line);
        } else {
            fields.push(line.to_owned());
        }
    }
    Ok(Entity {
        fields,
        body: full[pos + 4..].to_vec(),
    })
}

/// Felder, die den MIME-Aufbau beschreiben und für jede Ebene neu gesetzt werden.
fn structural(name: &str) -> bool {
    matches!(
        name,
        "mime-version" | "content-type" | "content-transfer-encoding"
    )
}

fn boundary(content: &[&[u8]]) -> String {
    loop {
        let mut b = [0u8; 18];
        getrandom::fill(&mut b).expect("Zufallsquelle nicht verfügbar");
        let s: String = b.iter().map(|x| format!("{x:02x}")).collect();
        let s = format!("=_smc_{s}");
        if !content
            .iter()
            .any(|c| c.windows(s.len()).any(|w| w == s.as_bytes()))
        {
            return s;
        }
    }
}

fn push_line(out: &mut Vec<u8>, s: &str) {
    out.extend_from_slice(s.as_bytes());
    out.extend_from_slice(b"\r\n");
}

/// `Content-Type`-Feld der Nachricht, wenn sie mehrteilig ist.
fn multipart_type(e: &Entity) -> Option<&str> {
    e.fields
        .iter()
        .find(|f| field_name(f) == "content-type")
        .map(String::as_str)
        .filter(|f| {
            f.split_once(':').is_some_and(|(_, v)| {
                v.trim_start()
                    .to_ascii_lowercase()
                    .starts_with("multipart/")
            })
        })
}

/// Innerer Teil: alle Kopfzeilen der Nachricht plus Header-Schutz.
fn payload(e: &Entity, hp: &str, outer: Option<&[String]>) -> Vec<u8> {
    let mut out = Vec::new();
    for f in &e.fields {
        if !structural(&field_name(f)) {
            push_line(&mut out, f);
        }
    }
    push_line(&mut out, "MIME-Version: 1.0");
    match multipart_type(e) {
        // Mehrteilig: Aufbau und Grenze übernehmen, Teile sind schon kodiert.
        Some(ct) => push_line(&mut out, &format!("{ct};\r\n hp=\"{hp}\"")),
        None => {
            push_line(
                &mut out,
                &format!("Content-Type: text/plain; charset=utf-8; hp=\"{hp}\""),
            );
            push_line(&mut out, "Content-Transfer-Encoding: quoted-printable");
        }
    }
    // HP-Outer nur bei Verschlüsselung (RFC 9788 Abschn. 2.2).
    for f in outer.unwrap_or_default() {
        push_line(&mut out, &format!("HP-Outer: {f}"));
    }
    out.extend_from_slice(b"\r\n");
    out.extend_from_slice(&escape_from(&e.body));
    out
}

/// Zeilen, die mit „From “ beginnen, ändern manche Mailserver zu „>From “.
/// In quoted-printable wird das „F“ deshalb kodiert (=46); der Text bleibt gleich.
fn escape_from(body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(body.len() + 16);
    let mut start = true;
    let mut i = 0;
    while i < body.len() {
        if start && body[i..].starts_with(b"From ") {
            out.extend_from_slice(b"=46");
            i += 1;
            start = false;
            continue;
        }
        out.push(body[i]);
        start = body[i] == b'\n';
        i += 1;
    }
    out
}

/// Prüft, dass der Klartext als quoted-printable vorliegt (7 bit). Nur dann
/// bleiben die signierten Bytes auf dem Transportweg unverändert.
/// Mehrteilig: Inhalt nur ASCII und außen keine andere Kodierung als 7 bit
/// (die Teile selbst sind quoted-printable).
fn check_plain(e: &Entity) -> Result<()> {
    let cte = e
        .fields
        .iter()
        .find(|f| field_name(f) == "content-transfer-encoding")
        .map(|f| f.to_ascii_lowercase());
    let ok = match multipart_type(e) {
        Some(_) => cte.as_deref().is_none_or(|c| c.contains("7bit")),
        None => cte.is_some_and(|c| c.contains("quoted-printable")),
    };
    if !ok || !e.body.is_ascii() {
        return Err(Error::Encryption);
    }
    Ok(())
}

/// `multipart/signed` (RFC 3156 Abschn. 5).
pub fn signed(full: &[u8], signer: &Cert) -> Result<Vec<u8>> {
    let e = split(full)?;
    check_plain(&e)?;
    let inner = payload(&e, "clear", None);
    let sig = message::sign_detached(&inner, signer)?;
    let b = boundary(&[&inner, &sig]);

    let mut out = Vec::new();
    for f in &e.fields {
        if !structural(&field_name(f)) {
            push_line(&mut out, f);
        }
    }
    push_line(&mut out, "MIME-Version: 1.0");
    push_line(
        &mut out,
        &format!(
            "Content-Type: multipart/signed; micalg=\"{MICALG}\";\r\n protocol=\"application/pgp-signature\";\r\n boundary=\"{b}\""
        ),
    );
    out.extend_from_slice(b"\r\n");
    push_line(
        &mut out,
        "This is an OpenPGP/MIME signed message (RFC 4880 and 3156)",
    );
    push_line(&mut out, &format!("--{b}"));
    out.extend_from_slice(&inner);
    out.extend_from_slice(b"\r\n");
    push_line(&mut out, &format!("--{b}"));
    push_line(
        &mut out,
        "Content-Type: application/pgp-signature; name=\"signature.asc\"",
    );
    push_line(&mut out, "Content-Description: OpenPGP digital signature");
    push_line(
        &mut out,
        "Content-Disposition: attachment; filename=\"signature.asc\"",
    );
    out.extend_from_slice(b"\r\n");
    out.extend_from_slice(&crlf(&sig));
    push_line(&mut out, &format!("--{b}--"));
    Ok(out)
}

/// `multipart/encrypted` (RFC 3156 Abschn. 4) mit Header-Schutz.
/// `recipients` muss den eigenen Schlüssel bereits enthalten.
/// `hide_subject`: Betreff außen durch `[...]` ersetzen.
pub fn encrypted(
    full: &[u8],
    recipients: &[Cert],
    signer: Option<&Cert>,
    hide_subject: bool,
) -> Result<Vec<u8>> {
    let e = split(full)?;
    check_plain(&e)?;
    // Außen sichtbare Felder; der Betreff wird auf Wunsch durch [...] ersetzt.
    let mut outer: Vec<String> = Vec::new();
    for f in &e.fields {
        match field_name(f).as_str() {
            n if structural(n) => {}
            "subject" if hide_subject => outer.push(format!("Subject: {OBSCURED_SUBJECT}")),
            // RFC 9788 hcp_baseline: Comments und Keywords außen entfernen.
            "comments" | "keywords" => {}
            _ => outer.push(f.clone()),
        }
    }
    let inner = payload(&e, "cipher", Some(&outer));
    let ct = message::encrypt(&inner, recipients, signer)?;
    let b = boundary(&[&ct]);

    let mut out = Vec::new();
    for f in &outer {
        push_line(&mut out, f);
    }
    push_line(&mut out, "MIME-Version: 1.0");
    push_line(
        &mut out,
        &format!(
            "Content-Type: multipart/encrypted;\r\n protocol=\"application/pgp-encrypted\";\r\n boundary=\"{b}\""
        ),
    );
    out.extend_from_slice(b"\r\n");
    push_line(
        &mut out,
        "This is an OpenPGP/MIME encrypted message (RFC 4880 and 3156)",
    );
    push_line(&mut out, &format!("--{b}"));
    push_line(&mut out, "Content-Type: application/pgp-encrypted");
    push_line(
        &mut out,
        "Content-Description: PGP/MIME version identification",
    );
    out.extend_from_slice(b"\r\n");
    push_line(&mut out, "Version: 1");
    out.extend_from_slice(b"\r\n");
    push_line(&mut out, &format!("--{b}"));
    push_line(
        &mut out,
        "Content-Type: application/octet-stream; name=\"encrypted.asc\"",
    );
    push_line(&mut out, "Content-Description: OpenPGP encrypted message");
    push_line(
        &mut out,
        "Content-Disposition: inline; filename=\"encrypted.asc\"",
    );
    out.extend_from_slice(b"\r\n");
    out.extend_from_slice(&crlf(&ct));
    push_line(&mut out, &format!("--{b}--"));
    Ok(out)
}

/// ASCII-Armor mit CRLF, endet mit Zeilenumbruch.
fn crlf(armor: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(armor.len() + armor.len() / 32);
    let mut prev = 0u8;
    for &c in armor {
        if c == b'\n' && prev != b'\r' {
            out.push(b'\r');
        }
        out.push(c);
        prev = c;
    }
    if !out.ends_with(b"\r\n") {
        out.extend_from_slice(b"\r\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zerlegen_mit_folgezeilen() {
        let e = split(b"Subject: a\r\nTo: x@example.org,\r\n y@example.org\r\nContent-Type: text/plain\r\n\r\nText\r\n").unwrap();
        assert_eq!(e.fields.len(), 3);
        assert_eq!(e.fields[1], "To: x@example.org,\r\n y@example.org");
        assert_eq!(e.body, b"Text\r\n");
        assert!(split(b"ohne Leerzeile").is_err());
    }

    #[test]
    fn nur_quoted_printable() {
        let e = split(b"Content-Transfer-Encoding: 8bit\r\n\r\nx").unwrap();
        assert!(check_plain(&e).is_err());
        let e = split("Content-Transfer-Encoding: quoted-printable\r\n\r\nä".as_bytes()).unwrap();
        assert!(check_plain(&e).is_err());
    }

    #[test]
    fn mehrteilig_behaelt_aufbau() {
        let e = split(b"Subject: a\r\nMIME-Version: 1.0\r\nContent-Type: multipart/alternative;\r\n boundary=\"x\"\r\n\r\n--x\r\nContent-Type: text/plain\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\nHallo\r\n--x--\r\n").unwrap();
        assert!(check_plain(&e).is_ok());
        let p = String::from_utf8(payload(&e, "cipher", None)).unwrap();
        assert!(p.contains(
            "Content-Type: multipart/alternative;\r\n boundary=\"x\";\r\n hp=\"cipher\""
        ));
        assert!(!p.contains("charset=utf-8; hp"));
        assert_eq!(p.matches("Content-Transfer-Encoding").count(), 1);
        // 8 bit außen oder Nicht-ASCII-Inhalt: abgelehnt.
        let e = split(
            "Content-Type: multipart/mixed; boundary=x\r\nContent-Transfer-Encoding: 8bit\r\n\r\nx"
                .as_bytes(),
        )
        .unwrap();
        assert!(check_plain(&e).is_err());
        let e = split("Content-Type: multipart/mixed; boundary=x\r\n\r\nä".as_bytes()).unwrap();
        assert!(check_plain(&e).is_err());
    }

    #[test]
    fn from_zeilen_kodiert() {
        assert_eq!(
            escape_from(b"From a\r\nx From b\r\nFrom c"),
            b"=46rom a\r\nx From b\r\n=46rom c"
        );
    }

    #[test]
    fn grenze_kommt_im_inhalt_nicht_vor() {
        let b = boundary(&[b"abc"]);
        assert!(b.starts_with("=_smc_"));
        assert_eq!(b.len(), 6 + 36);
    }
}
