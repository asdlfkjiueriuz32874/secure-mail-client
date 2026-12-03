//! Robustheitstests für das Einlesen fremder Nachrichten (Fuzzing mit
//! begrenzten Eingaben, deterministisch). Erwartung: kein Absturz, keine
//! Endlosschleife, Ergebnis oder sauberer Fehler.

use std::time::{Duration, Instant};

use mailkern::mime;

/// Einfacher deterministischer Zufallsgenerator (Reproduzierbarkeit).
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

const SAMEN: &[&[u8]] = &[
    b"From: a@example.org\r\nTo: b@example.org\r\nSubject: =?utf-8?B?w6TDtsO8?=\r\n\r\nText\r\n",
    b"From: a@example.org\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"x\"\r\n\r\n--x\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\nH=C3=A4llo=\r\n\r\n--x\r\nContent-Type: application/octet-stream; name=\"a.bin\"\r\nContent-Transfer-Encoding: base64\r\n\r\nAAECAwQ=\r\n--x--\r\n",
    b"From: a@example.org\r\nContent-Type: message/rfc822\r\n\r\nFrom: b@example.org\r\nSubject: innen\r\n\r\ninnen\r\n",
    b"Subject: x\r\nContent-Type: text/html\r\n\r\n<html><body><table><tr><td>a</td></tr></table><a href='https://example.org'>l</a></body></html>\r\n",
];

const BAUSTEINE: &[&[u8]] = &[
    b"\r\n",
    b"--x\r\n",
    b"--x--\r\n",
    b"Content-Type: multipart/mixed; boundary=\"x\"\r\n",
    b"Content-Transfer-Encoding: base64\r\n",
    b"=?utf-8?Q?=C3=A4?=",
    b"=?",
    b"\x00\xff\xfe",
    b"<html><script>",
    b"\xe2\x80\xae",
    b": ;;\"\"<<>>",
];

fn mutate(rng: &mut Rng, input: &[u8]) -> Vec<u8> {
    let mut v = input.to_vec();
    for _ in 0..1 + rng.below(8) {
        match rng.below(5) {
            0 if !v.is_empty() => {
                let i = rng.below(v.len());
                v[i] = rng.next() as u8;
            }
            1 if !v.is_empty() => {
                let i = rng.below(v.len());
                let len = rng.below(v.len() - i);
                v.drain(i..i + len);
            }
            2 => {
                let i = rng.below(v.len() + 1);
                let b = BAUSTEINE[rng.below(BAUSTEINE.len())];
                v.splice(i..i, b.iter().copied());
            }
            3 if !v.is_empty() => {
                let i = rng.below(v.len());
                let len = rng.below((v.len() - i).min(256));
                let chunk: Vec<u8> = v[i..i + len].to_vec();
                for _ in 0..rng.below(20) {
                    v.extend_from_slice(&chunk);
                }
            }
            _ => {
                let n = rng.below(64);
                for _ in 0..n {
                    v.push(rng.next() as u8);
                }
            }
        }
        v.truncate(256 * 1024);
    }
    v
}

fn pruefe(raw: &[u8]) {
    let t = Instant::now();
    let _ = mime::summarize(raw);
    if let Ok(r) = mime::reply_info(raw) {
        assert!(r.references.len() <= 50);
        assert!(r.reply_to.iter().all(|a| !a.contains('\n')));
    }
    if let Ok(v) = mime::view(raw) {
        // Ausgaben bleiben bereinigt und begrenzt.
        assert!(v.text.len() <= mime::MAX_TEXT);
        assert!(!v.subject.contains('\n') && !v.subject.contains('\u{202E}'));
        for a in &v.attachments {
            assert!(!a.name.contains('/') && !a.name.contains('\\'));
            assert!(!a.name.is_empty());
        }
    }
    assert!(
        t.elapsed() < Duration::from_secs(5),
        "Einlesen dauerte zu lange ({:?}, {} Bytes)",
        t.elapsed(),
        raw.len()
    );
}

#[test]
fn zufaellige_veraenderungen() {
    let mut rng = Rng(0x5EC0_4E4D_A11C_1E47);
    for runde in 0..3000 {
        let samen = SAMEN[runde % SAMEN.len()];
        let raw = mutate(&mut rng, samen);
        pruefe(&raw);
    }
}

#[test]
fn reiner_zufall() {
    let mut rng = Rng(0xDEAD_BEEF_0042_1337);
    for _ in 0..1000 {
        let len = rng.below(4096);
        let raw: Vec<u8> = (0..len).map(|_| rng.next() as u8).collect();
        pruefe(&raw);
    }
}

#[test]
fn tief_verschachtelte_multiparts() {
    let tiefe = 2000;
    let mut raw = String::from("From: a@example.org\r\nMIME-Version: 1.0\r\n");
    for i in 0..tiefe {
        raw.push_str(&format!(
            "Content-Type: multipart/mixed; boundary=\"b{i}\"\r\n\r\n--b{i}\r\n"
        ));
    }
    raw.push_str("Content-Type: text/plain\r\n\r\ninnen\r\n");
    for i in (0..tiefe).rev() {
        raw.push_str(&format!("--b{i}--\r\n"));
    }
    pruefe(raw.as_bytes());
}

#[test]
fn sehr_viele_teile_werden_abgelehnt_oder_begrenzt() {
    let mut raw = String::from(
        "From: a@example.org\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"x\"\r\n\r\n",
    );
    for _ in 0..5000 {
        raw.push_str("--x\r\nContent-Type: text/plain\r\n\r\nt\r\n");
    }
    raw.push_str("--x--\r\n");
    pruefe(raw.as_bytes());
    assert!(
        mime::view(raw.as_bytes()).is_err(),
        "über MAX_PARTS muss abgelehnt werden"
    );
}

#[test]
fn verschachtelte_weitergeleitete_nachrichten() {
    let mut raw = String::from("Subject: innen\r\n\r\nkern\r\n");
    for _ in 0..200 {
        raw = format!("From: a@example.org\r\nContent-Type: message/rfc822\r\n\r\n{raw}");
    }
    pruefe(raw.as_bytes());
}

#[test]
fn riesige_kopfzeilen_und_encoded_words() {
    let mut raw = String::from("Subject: ");
    for _ in 0..20_000 {
        raw.push_str("=?utf-8?B?w6Q=?= ");
    }
    raw.push_str("\r\nFrom: ");
    for i in 0..5_000 {
        raw.push_str(&format!("n{i} <n{i}@example.org>, "));
    }
    raw.push_str("\r\n\r\nx\r\n");
    pruefe(raw.as_bytes());
}
