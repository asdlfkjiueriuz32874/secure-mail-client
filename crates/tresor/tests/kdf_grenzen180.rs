//! #180: Obergrenzen für Argon2-Parameter aus Kopfdateien und Sicherungen.
//! Genau zulässige Werte gehen, jeweils ein Schritt darüber wird vor jeder
//! Speicherreservierung abgelehnt. Messung: `cargo test -p tresor --release
//! --test kdf_grenzen180 -- --ignored --nocapture`.

use std::time::Instant;

use tresor::{Error, KdfParams};

/// Zufällige Bytes zur Laufzeit (keine festen Passwörter oder Salts).
fn zufall<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).unwrap();
    b
}

fn p(m: u32, t: u32, l: u32) -> KdfParams {
    KdfParams {
        memory_kib: m,
        iterations: t,
        parallelism: l,
    }
}

#[test]
fn vorgabe_bleibt_gueltig() {
    KdfParams::RECOMMENDED.validate().unwrap();
    KdfParams::MINIMUM.validate().unwrap();
    assert_eq!(KdfParams::RECOMMENDED, p(64 * 1024, 3, 4));
}

#[test]
fn grenzen_genau_und_einen_schritt_darueber() {
    let max_m = KdfParams::MAX_MEMORY_KIB;
    let max_t = KdfParams::MAX_ITERATIONS;
    let max_p = KdfParams::MAX_PARALLELISM;
    // Speicher: genau 1 GiB bei t=3 (Aufwand 3 GiB) geht, 1 KiB mehr nicht.
    p(max_m, 3, 4).validate().unwrap();
    assert!(matches!(
        p(max_m + 1, 3, 4).validate(),
        Err(Error::CorruptHeader)
    ));
    // Durchläufe: 12 bei 64 MiB geht, 13 nicht.
    p(64 * 1024, max_t, 4).validate().unwrap();
    assert!(p(64 * 1024, max_t + 1, 4).validate().is_err());
    // Parallelität: 16 geht, 17 nicht.
    p(64 * 1024, 3, max_p).validate().unwrap();
    assert!(p(64 * 1024, 3, max_p + 1).validate().is_err());
    // Gesamtaufwand: 256 MiB × 12 = 3 GiB geht, 257 MiB × 12 nicht.
    p(256 * 1024, 12, 4).validate().unwrap();
    assert!(p(257 * 1024, 12, 4).validate().is_err());
    // Untergrenzen bleiben.
    assert!(p(64 * 1024 - 1, 3, 4).validate().is_err());
    assert!(p(64 * 1024, 2, 4).validate().is_err());
    assert!(p(64 * 1024, 3, 0).validate().is_err());
    // Werte, die früher galten (4 GiB, t=64, p=64), sind abgelehnt.
    assert!(p(4 * 1024 * 1024, 3, 4).validate().is_err());
    assert!(p(64 * 1024, 64, 4).validate().is_err());
    assert!(p(64 * 1024, 3, 64).validate().is_err());
}

#[test]
fn manipulierte_werte_werden_ohne_ableitung_abgelehnt() {
    // Die Ablehnung kommt sofort, ohne Speicher zu reservieren.
    let salt = zufall::<{ tresor::kdf::SALT_LEN }>();
    let pw = zufall::<16>();
    let t = Instant::now();
    assert!(matches!(
        tresor::kdf::derive_kek(&pw, &salt, &p(u32::MAX, u32::MAX, u32::MAX)),
        Err(Error::CorruptHeader)
    ));
    assert!(t.elapsed().as_millis() < 50);
}

/// Messung für docs/argon2-grenzen.md (nicht im normalen Lauf).
#[test]
#[ignore]
fn messung() {
    let salt = zufall::<{ tresor::kdf::SALT_LEN }>();
    let pw = zufall::<16>();
    for (name, k) in [
        ("Vorgabe 64 MiB t=3 p=4", KdfParams::RECOMMENDED),
        (
            "1 GiB t=3 p=4 (Grenze Speicher)",
            p(KdfParams::MAX_MEMORY_KIB, 3, 4),
        ),
        ("256 MiB t=12 p=4 (Grenze Aufwand)", p(256 * 1024, 12, 4)),
    ] {
        let t = Instant::now();
        tresor::kdf::derive_kek(&pw, &salt, &k).unwrap();
        println!("{name}: {:.2} s", t.elapsed().as_secs_f64());
    }
}
