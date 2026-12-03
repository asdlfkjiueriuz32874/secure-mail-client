//! Robustheitstests für das Einlesen von OpenPGP-Schlüsseln (Fuzzing mit
//! begrenzten Eingaben, deterministisch). Erwartung: kein Absturz, sauberer
//! Fehler oder Ergebnis, begrenzte Laufzeit.

use std::time::{Duration, Instant};

use mailkern::openpgp::keys;
use sequoia_openpgp::cert::prelude::*;
use sequoia_openpgp::parse::Parse;
use sequoia_openpgp::serialize::SerializeInto;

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

fn binaer(name: &str) -> Vec<u8> {
    let data = std::fs::read(format!(
        "{}/tests/fixtures/pgp/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    Cert::from_bytes(&data).unwrap().to_vec().unwrap()
}

fn pruefe(data: &[u8]) {
    let t = Instant::now();
    if let Ok(parser) = CertParser::from_bytes(data) {
        for k in parser.take(60) {
            let Ok(k) = k else { continue };
            let info = keys::evaluate(&k, 1_800_000_000);
            assert!(info.fingerprint.len() == 40 || info.fingerprint.len() == 64);
            for u in &info.user_ids {
                assert!(!u.contains('\n') && !u.contains('\u{202E}'));
            }
        }
    }
    assert!(
        t.elapsed() < Duration::from_secs(10),
        "zu langsam: {:?}",
        t.elapsed()
    );
}

#[test]
fn veraenderte_schluessel() {
    let samen: Vec<Vec<u8>> = [
        "gpg-kontakt.asc",
        "rsa3072.asc",
        "widerrufen.asc",
        "abgelaufen.asc",
    ]
    .iter()
    .map(|n| binaer(n))
    .collect();
    let mut rng = Rng(0x0123_4567_89AB_CDEF);
    for runde in 0..1500 {
        let mut v = samen[runde % samen.len()].clone();
        for _ in 0..1 + rng.below(6) {
            match rng.below(4) {
                0 => {
                    let i = rng.below(v.len());
                    v[i] = rng.next() as u8;
                }
                1 => {
                    let i = rng.below(v.len());
                    let n = rng.below(v.len() - i);
                    v.drain(i..i + n);
                }
                2 => {
                    let i = rng.below(v.len());
                    let n = rng.below((v.len() - i).min(200));
                    let c: Vec<u8> = v[i..i + n].to_vec();
                    v.splice(i..i, c);
                }
                _ => {
                    let i = rng.below(v.len() + 1);
                    let b: Vec<u8> = (0..rng.below(32)).map(|_| rng.next() as u8).collect();
                    v.splice(i..i, b);
                }
            }
        }
        pruefe(&v);
    }
}

#[test]
fn zufall_und_armor() {
    let mut rng = Rng(0xFEED_FACE_CAFE_BEEF);
    for _ in 0..500 {
        let n = rng.below(2048);
        let v: Vec<u8> = (0..n).map(|_| rng.next() as u8).collect();
        pruefe(&v);
        let mut a = b"-----BEGIN PGP PUBLIC KEY BLOCK-----\n\n".to_vec();
        a.extend((0..rng.below(800)).map(|_| b"ABCDEFGHabcdefgh0123456789+/=\n"[rng.below(30)]));
        a.extend_from_slice(b"\n-----END PGP PUBLIC KEY BLOCK-----\n");
        pruefe(&a);
    }
}
