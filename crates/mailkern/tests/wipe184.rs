//! #184: Vom Relay nur `smc-config.v4`; Wipe-Anweisungen versiegelt mit
//! Einmal-Kennung, jede Kennung nur einmal; Umfang bestimmt das Relay (#186); Protokoll
//! bleibt mit älteren Einträgen lesbar. Nur synthetische Daten, Tokens zur
//! Laufzeit erzeugt.

use base64::Engine as _;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use mailkern::Error;
use mailkern::autoconfig::{self, Fetched, WipeEntry, WipeOrder, WipeRecord, WipeScope};

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::URL_SAFE_NO_PAD;
const NOW: i64 = 1_797_000_000;

fn random(n: usize) -> Vec<u8> {
    let mut v = vec![0u8; n];
    getrandom::fill(&mut v).unwrap();
    v
}

fn token() -> String {
    B64.encode(random(32))
}

/// Versiegelt wie `smc-relay seal`.
fn seal(token: &str, plain: &[u8]) -> String {
    let (salt, nonce) = (random(32), random(24));
    let ikm = B64.decode(token).unwrap();
    let mut key = chacha20poly1305::Key::default();
    hkdf::Hkdf::<sha2::Sha256>::new(Some(&salt), &ikm)
        .expand(b"smc-config.v4 key", key.as_mut_slice())
        .unwrap();
    let ct = chacha20poly1305::XChaCha20Poly1305::new(&key)
        .encrypt(
            chacha20poly1305::XNonce::from_slice(&nonce),
            Payload {
                msg: plain,
                aad: b"smc-config.v4",
            },
        )
        .unwrap();
    format!(
        r#"{{"version":4,"encrypted":true,"alg":"hkdf-sha256+xchacha20poly1305","salt":"{}","nonce":"{}","ciphertext":"{}"}}"#,
        B64.encode(&salt),
        B64.encode(&nonce),
        B64.encode(&ct)
    )
}

fn wipe(scope: &str, id: &str, issued: i64) -> String {
    format!(r#"{{"version":2,"wipe":{{"scope":"{scope}"}},"id":"{id}","issued":{issued}}}"#)
}

#[test]
fn versiegelte_wipe_anweisung_mit_kennung() {
    let t = token();
    let id = "w-0123456789abcdef";
    match autoconfig::parse_fetched_at(
        seal(&t, wipe("all", id, NOW).as_bytes()).as_bytes(),
        &t,
        NOW,
    ) {
        Ok(Fetched::SealedWipe(o)) => assert_eq!(
            o,
            WipeOrder {
                scope: WipeScope::All,
                id: id.into(),
                issued: NOW
            }
        ),
        other => panic!("{other:?}"),
    }
    // Mit fremdem Token: nichts.
    assert!(
        autoconfig::parse_fetched_at(
            seal(&t, wipe("all", id, NOW).as_bytes()).as_bytes(),
            &token(),
            NOW
        )
        .is_err()
    );
}

#[test]
fn klartext_wird_nie_angenommen() {
    let t = token();
    for doc in [
        r#"{"version":1,"accounts":[],"dav":[]}"#.to_owned(),
        r#"{"version":3,"accounts":[],"dav":[]}"#.to_owned(),
        r#"{"version":2,"wipe":{"scope":"all"}}"#.to_owned(),
        wipe("all", "w-0123456789abcdef", NOW),
    ] {
        assert!(
            matches!(
                autoconfig::parse_fetched_at(doc.as_bytes(), &t, NOW),
                Err(Error::InvalidInput(_))
            ),
            "{doc}"
        );
    }
}

#[test]
fn ungueltige_wipe_anweisungen_loeschen_nichts() {
    let t = token();
    let faelle = [
        r#"{"version":2,"wipe":{"scope":"all"}}"#.to_owned(),
        wipe("all", "kurz", NOW),
        wipe("all", &"x".repeat(65), NOW),
        wipe("all", "w-0123456789abcd!f", NOW),
        wipe("ALL", "w-0123456789abcdef", NOW),
        wipe("all", "w-0123456789abcdef", 0),
        // Mehr als 24 Stunden in der Zukunft.
        wipe("all", "w-0123456789abcdef", NOW + 24 * 3600 + 1),
        format!(
            r#"{{"version":2,"wipe":{{"scope":"all"}},"id":"w-0123456789abcdef","issued":{NOW},"x":1}}"#
        ),
        format!(
            r#"{{"version":2,"wipe":{{"scope":"all"}},"id":"w-0123456789abcdef","issued":"{NOW}"}}"#
        ),
    ];
    for doc in faelle {
        let r = autoconfig::parse_fetched_at(seal(&t, doc.as_bytes()).as_bytes(), &t, NOW);
        assert!(
            !matches!(r, Ok(Fetched::SealedWipe(_) | Fetched::Wipe(_))),
            "{doc}: {r:?}"
        );
    }
    // Knapp in der Zukunft (Uhrabweichung) gilt.
    assert!(matches!(
        autoconfig::parse_fetched_at(
            seal(
                &t,
                wipe("managed", "w-0123456789abcdef", NOW + 3600).as_bytes()
            )
            .as_bytes(),
            &t,
            NOW
        ),
        Ok(Fetched::SealedWipe(_))
    ));
}

fn eintrag(id: Option<&str>, complete: Option<bool>) -> WipeEntry {
    WipeEntry {
        record: WipeRecord {
            at: NOW,
            scope: WipeScope::Managed,
            accounts: 1,
            dav: 0,
            failed: 0,
        },
        id: id.map(str::to_owned),
        refused: false,
        complete,
    }
}

#[test]
fn kennung_nur_einmal_und_protokoll_kompatibel() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("fernloeschung.json");
    // Älterer Eintrag ohne neue Felder.
    autoconfig::append_wipe_log(
        &path,
        WipeRecord {
            at: NOW - 10,
            scope: WipeScope::All,
            accounts: 2,
            dav: 1,
            failed: 0,
        },
    )
    .unwrap();
    assert!(!autoconfig::wipe_seen(&path, "w-0123456789abcdef"));
    // Begonnen, dann Ergebnis: ein Eintrag je Kennung.
    autoconfig::append_wipe_entry(&path, eintrag(Some("w-0123456789abcdef"), None)).unwrap();
    assert!(autoconfig::wipe_seen(&path, "w-0123456789abcdef"));
    autoconfig::append_wipe_entry(&path, eintrag(Some("w-0123456789abcdef"), Some(false))).unwrap();
    let e = autoconfig::wipe_entries(&path);
    assert_eq!(e.len(), 2);
    assert_eq!(e[0].complete, Some(false));
    assert_eq!(e[1].id, None);
    // Alte Sicht bleibt lesbar.
    assert_eq!(autoconfig::wipe_log(&path).len(), 2);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains(r#""id": "w-0123456789abcdef""#), "{text}");
}

/// #186 (ersetzt die Tests der früheren Obergrenze, Zustimmung Andreas
/// 2026-12-20): Den Umfang legt allein das Relay fest; eine früher
/// gespeicherte lokale Grenze wird entfernt und spielt keine Rolle.
#[test]
fn fruehere_obergrenze_wird_entfernt() {
    let tmp = tempfile::tempdir().unwrap();
    let v = tresor::Vault::create(
        &tmp.path().join("t"),
        &testserver::random_secret(),
        tresor::KdfParams::MINIMUM,
    )
    .unwrap();
    v.with_conn(|c, _| {
        c.execute(
            "INSERT INTO settings(key, value) VALUES ('relay.wipe_limit', 'none')",
            [],
        )?;
        autoconfig::clear_wipe_limit(c).unwrap();
        let n: i64 = c.query_row(
            "SELECT count(*) FROM settings WHERE key = 'relay.wipe_limit'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(n, 0);
        // Ohne gespeicherten Wert: kein Fehler.
        autoconfig::clear_wipe_limit(c).unwrap();
        Ok(())
    })
    .unwrap();
}

/// #186: Beide Umfänge werden als ausführbare Anweisung geliefert.
#[test]
fn beide_umfaenge_werden_ausgefuehrt() {
    let t = token();
    for (scope, want) in [("managed", WipeScope::Managed), ("all", WipeScope::All)] {
        match autoconfig::parse_fetched_at(
            seal(&t, wipe(scope, "w-0123456789abcdef", NOW).as_bytes()).as_bytes(),
            &t,
            NOW,
        ) {
            Ok(Fetched::SealedWipe(o)) => assert_eq!(o.scope, want),
            other => panic!("{scope}: {other:?}"),
        }
    }
}
