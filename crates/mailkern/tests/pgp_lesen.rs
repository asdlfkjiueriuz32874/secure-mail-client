//! Lesen verschlüsselter und signierter Nachrichten (PGP/MIME, RFC 3156).
//! Nur synthetische Schlüssel und Nachrichten; Schlüssel je Testlauf neu.

use mailkern::openpgp::message::{self, Signature};
use mailkern::openpgp::pgpmime;
use openpgp::cert::prelude::*;
use sequoia_openpgp as openpgp;

const KANARIE: &str = "KANARIE-geheim-5b2e";

fn schluessel(uid: &str) -> Cert {
    CertBuilder::general_purpose(Some(uid))
        .generate()
        .unwrap()
        .0
}

struct Leute {
    alice: Cert,
    bob: Cert,
    eve: Cert,
}

fn leute() -> Leute {
    Leute {
        alice: schluessel("Alice <alice@example.org>"),
        bob: schluessel("Bob <bob@example.org>"),
        eve: schluessel("Eve <eve@example.org>"),
    }
}

fn oeffentlich(c: &Cert) -> Cert {
    c.clone().strip_secret_key_material()
}

fn innen(subject: Option<&str>, text: &str) -> Vec<u8> {
    let mut s = String::from("Content-Type: text/plain; charset=utf-8\r\n");
    if let Some(sub) = subject {
        s.push_str(&format!("Subject: {sub}\r\n"));
    }
    s.push_str(&format!("\r\n{text}\r\n"));
    s.into_bytes()
}

fn verschluesselt(from: &str, armored: &[u8]) -> Vec<u8> {
    let mut m = format!(
        "From: {from}\r\nTo: Alice <alice@example.org>\r\nSubject: ...\r\nDate: Wed, 02 Dec 2026 10:00:00 +0000\r\nMIME-Version: 1.0\r\nContent-Type: multipart/encrypted; protocol=\"application/pgp-encrypted\"; boundary=\"grenze1\"\r\n\r\nOpenPGP/MIME\r\n--grenze1\r\nContent-Type: application/pgp-encrypted\r\nContent-Description: PGP/MIME version identification\r\n\r\nVersion: 1\r\n\r\n--grenze1\r\nContent-Type: application/octet-stream; name=\"encrypted.asc\"\r\nContent-Disposition: inline; filename=\"encrypted.asc\"\r\n\r\n"
    )
    .into_bytes();
    m.extend_from_slice(armored);
    m.extend_from_slice(b"\r\n--grenze1--\r\n");
    m
}

fn signiert(from: &str, teil: &[u8], sig: &[u8]) -> Vec<u8> {
    let mut m = format!(
        "From: {from}\r\nTo: Alice <alice@example.org>\r\nSubject: Signiert\r\nMIME-Version: 1.0\r\nContent-Type: multipart/signed; micalg=pgp-sha512; protocol=\"application/pgp-signature\"; boundary=\"grenze2\"\r\n\r\n--grenze2\r\n"
    )
    .into_bytes();
    m.extend_from_slice(teil);
    m.extend_from_slice(
        b"\r\n--grenze2\r\nContent-Type: application/pgp-signature; name=\"signature.asc\"\r\n\r\n",
    );
    m.extend_from_slice(sig);
    m.extend_from_slice(b"\r\n--grenze2--\r\n");
    m
}

fn bekannte(l: &Leute) -> Vec<Cert> {
    vec![oeffentlich(&l.alice), oeffentlich(&l.bob)]
}

// ------------------------------------------------------------- Normalfälle

#[test]
fn verschluesselt_und_signiert_lesen() {
    let l = leute();
    let ct = message::encrypt(
        &innen(Some("Geheimer Betreff"), KANARIE),
        &[oeffentlich(&l.alice)],
        Some(&l.bob),
    )
    .unwrap();
    let raw = verschluesselt("Bob <bob@example.org>", &ct);
    let o = pgpmime::open(&raw, std::slice::from_ref(&l.alice), &bekannte(&l)).unwrap();
    assert!(o.crypto.encrypted);
    assert!(o.crypto.decrypt_error.is_none());
    assert!(o.view.text.contains(KANARIE));
    assert_eq!(o.view.subject, "Geheimer Betreff");
    assert!(o.crypto.protected_subject);
    assert!(matches!(
        o.crypto.signatures.as_slice(),
        [Signature::Good {
            sender_matches: true,
            ..
        }]
    ));
    // Der Rohtext enthält den Klartext nicht.
    assert!(!raw.windows(KANARIE.len()).any(|w| w == KANARIE.as_bytes()));
}

#[test]
fn signiert_lesen() {
    let l = leute();
    let teil = innen(None, "Signierter Text");
    let sig = message::sign_detached(&teil, &l.bob).unwrap();
    let raw = signiert("Bob <bob@example.org>", &teil, &sig);
    let o = pgpmime::open(&raw, &[], &bekannte(&l)).unwrap();
    assert!(!o.crypto.encrypted);
    assert!(o.view.text.contains("Signierter Text"));
    assert!(matches!(
        o.crypto.signatures.as_slice(),
        [Signature::Good {
            sender_matches: true,
            ..
        }]
    ));
}

#[test]
fn verschluesselt_mit_innerer_signatur_nach_rfc3156() {
    let l = leute();
    let teil = innen(None, "Innen signiert");
    let sig = message::sign_detached(&teil, &l.bob).unwrap();
    let mut inner = b"Content-Type: multipart/signed; micalg=pgp-sha512; protocol=\"application/pgp-signature\"; boundary=\"in\"\r\n\r\n--in\r\n".to_vec();
    inner.extend_from_slice(&teil);
    inner.extend_from_slice(b"\r\n--in\r\nContent-Type: application/pgp-signature\r\n\r\n");
    inner.extend_from_slice(&sig);
    inner.extend_from_slice(b"\r\n--in--\r\n");
    let ct = message::encrypt(&inner, &[oeffentlich(&l.alice)], None).unwrap();
    let o = pgpmime::open(
        &verschluesselt("Bob <bob@example.org>", &ct),
        std::slice::from_ref(&l.alice),
        &bekannte(&l),
    )
    .unwrap();
    assert!(o.view.text.contains("Innen signiert"));
    assert!(matches!(
        o.crypto.signatures.as_slice(),
        [Signature::Good { .. }]
    ));
}

// ------------------------------------------------------------- Negativfälle

#[test]
fn manipulierter_geheimtext_gibt_nichts_frei() {
    let l = leute();
    let ct = message::encrypt(&innen(None, KANARIE), &[oeffentlich(&l.alice)], None).unwrap();
    // Armor dekodieren, ein Byte im verschlüsselten Datenpaket ändern,
    // wieder als Binärdaten einbetten.
    let mut bin = Vec::new();
    std::io::Read::read_to_end(
        &mut openpgp::armor::Reader::from_bytes(&ct, openpgp::armor::ReaderMode::Tolerant(None)),
        &mut bin,
    )
    .unwrap();
    let n = bin.len() - 30;
    bin[n] ^= 0x01;
    let o = pgpmime::open(
        &verschluesselt("Bob <bob@example.org>", &bin),
        std::slice::from_ref(&l.alice),
        &bekannte(&l),
    )
    .unwrap();
    assert!(o.crypto.decrypt_error.is_some());
    assert!(o.view.text.is_empty());
    assert!(o.content.is_empty());
    assert!(!o.view.text.contains(KANARIE));
}

#[test]
fn abgeschnittener_geheimtext_gibt_nichts_frei() {
    let l = leute();
    let gross = format!("{KANARIE}\r\n{}", "x".repeat(50_000));
    let ct = message::encrypt(&innen(None, &gross), &[oeffentlich(&l.alice)], None).unwrap();
    let halb = &ct[..ct.len() / 2];
    let o = pgpmime::open(
        &verschluesselt("Bob <bob@example.org>", halb),
        std::slice::from_ref(&l.alice),
        &bekannte(&l),
    )
    .unwrap();
    assert!(o.crypto.decrypt_error.is_some());
    assert!(o.view.text.is_empty() && o.content.is_empty());
}

#[test]
fn fremder_empfaenger_kein_schluessel() {
    let l = leute();
    let ct = message::encrypt(&innen(None, KANARIE), &[oeffentlich(&l.eve)], None).unwrap();
    let o = pgpmime::open(
        &verschluesselt("Bob <bob@example.org>", &ct),
        std::slice::from_ref(&l.alice),
        &bekannte(&l),
    )
    .unwrap();
    assert!(
        o.crypto
            .decrypt_error
            .as_deref()
            .unwrap()
            .contains("Kein passender")
    );
    assert!(o.view.text.is_empty());
}

#[test]
fn kontotrennung_nur_eigene_schluessel() {
    // Nachricht an Alice; geöffnet im Konto von Bob (nur Bobs Schlüssel).
    let l = leute();
    let ct = message::encrypt(&innen(None, KANARIE), &[oeffentlich(&l.alice)], None).unwrap();
    let o = pgpmime::open(
        &verschluesselt("Bob <bob@example.org>", &ct),
        std::slice::from_ref(&l.bob),
        &bekannte(&l),
    )
    .unwrap();
    assert!(o.crypto.decrypt_error.is_some());
    assert!(!o.view.text.contains(KANARIE));
}

#[test]
fn ohne_eigenen_schluessel() {
    let l = leute();
    let ct = message::encrypt(&innen(None, KANARIE), &[oeffentlich(&l.alice)], None).unwrap();
    let o = pgpmime::open(
        &verschluesselt("Bob <bob@example.org>", &ct),
        &[],
        &bekannte(&l),
    )
    .unwrap();
    assert!(o.crypto.decrypt_error.is_some());
}

#[test]
fn veraenderter_signierter_inhalt() {
    let l = leute();
    let teil = innen(None, "Überweise 10 Euro");
    let sig = message::sign_detached(&teil, &l.bob).unwrap();
    let falsch = innen(None, "Überweise 99 Euro");
    let o = pgpmime::open(
        &signiert("Bob <bob@example.org>", &falsch, &sig),
        &[],
        &bekannte(&l),
    )
    .unwrap();
    assert!(matches!(
        o.crypto.signatures.as_slice(),
        [Signature::Bad { .. }]
    ));
}

#[test]
fn unbekannter_signierer() {
    let l = leute();
    let teil = innen(None, "Von Eve");
    let sig = message::sign_detached(&teil, &l.eve).unwrap();
    let o = pgpmime::open(
        &signiert("Eve <eve@example.org>", &teil, &sig),
        &[],
        &bekannte(&l),
    )
    .unwrap();
    assert!(matches!(
        o.crypto.signatures.as_slice(),
        [Signature::UnknownKey { .. }]
    ));
}

#[test]
fn absender_passt_nicht_zum_schluessel() {
    // Bob signiert, gibt sich aber als Carol aus.
    let l = leute();
    let teil = innen(None, "Ich bin Carol");
    let sig = message::sign_detached(&teil, &l.bob).unwrap();
    let o = pgpmime::open(
        &signiert("Carol <carol@example.org>", &teil, &sig),
        &[],
        &bekannte(&l),
    )
    .unwrap();
    assert!(matches!(
        o.crypto.signatures.as_slice(),
        [Signature::Good {
            sender_matches: false,
            ..
        }]
    ));
}

#[test]
fn widerrufener_signierer() {
    let l = leute();
    let teil = innen(None, "Text");
    let sig = message::sign_detached(&teil, &l.bob).unwrap();
    // Bob widerruft danach seinen Schlüssel.
    let mut signer = l
        .bob
        .primary_key()
        .key()
        .clone()
        .parts_into_secret()
        .unwrap()
        .into_keypair()
        .unwrap();
    let rev = l
        .bob
        .revoke(
            &mut signer,
            openpgp::types::ReasonForRevocation::KeyCompromised,
            b"kompromittiert",
        )
        .unwrap();
    let bob_widerrufen = l.bob.clone().insert_packets(vec![rev]).unwrap().0;
    let publics = vec![oeffentlich(&l.alice), oeffentlich(&bob_widerrufen)];
    let o = pgpmime::open(
        &signiert("Bob <bob@example.org>", &teil, &sig),
        &[],
        &publics,
    )
    .unwrap();
    assert!(
        !matches!(o.crypto.signatures.as_slice(), [Signature::Good { .. }]),
        "Signatur eines kompromittierten Schlüssels darf nicht als gültig gelten"
    );
}

#[test]
fn inline_pgp_wird_gemeldet() {
    // Seit Etappe 19 wird Inline-PGP verarbeitet: ohne passenden Schlüssel
    // (bzw. bei kaputtem Block) Fehler und kein Inhalt.
    let raw = b"From: a@example.org\r\nSubject: x\r\n\r\n-----BEGIN PGP MESSAGE-----\r\n\r\nhQEM\r\n-----END PGP MESSAGE-----\r\n";
    let o = pgpmime::open(raw, &[], &[]).unwrap();
    assert!(o.crypto.inline_pgp);
    assert!(o.crypto.encrypted);
    assert!(o.crypto.decrypt_error.is_some());
    assert!(o.view.text.is_empty());
}

#[test]
fn falsches_protokoll_wird_nicht_entschluesselt() {
    let l = leute();
    let ct = message::encrypt(&innen(None, KANARIE), &[oeffentlich(&l.alice)], None).unwrap();
    let raw = String::from_utf8(verschluesselt("Bob <bob@example.org>", &ct))
        .unwrap()
        .replace("application/pgp-encrypted\"", "application/x-anders\"");
    let o = pgpmime::open(
        raw.as_bytes(),
        std::slice::from_ref(&l.alice),
        &bekannte(&l),
    )
    .unwrap();
    assert!(!o.crypto.encrypted);
    assert!(!o.view.text.contains(KANARIE));
}

// ------------------------------------------------------------- Robustheit

#[test]
fn veraenderte_pgp_mime_nachrichten() {
    let l = leute();
    let ct = message::encrypt(
        &innen(Some("S"), KANARIE),
        &[oeffentlich(&l.alice)],
        Some(&l.bob),
    )
    .unwrap();
    let samen = verschluesselt("Bob <bob@example.org>", &ct);
    let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut rnd = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    for _ in 0..300 {
        let mut v = samen.clone();
        for _ in 0..1 + rnd() % 5 {
            let i = (rnd() as usize) % v.len();
            match rnd() % 3 {
                0 => v[i] = rnd() as u8,
                1 => {
                    v.remove(i);
                }
                _ => v.insert(i, rnd() as u8),
            }
        }
        if let Ok(o) = pgpmime::open(&v, std::slice::from_ref(&l.alice), &bekannte(&l)) {
            // Entweder sauber entschlüsselt (Veränderung außerhalb des
            // geschützten Teils) oder kein Inhalt.
            if o.crypto.decrypt_error.is_some() {
                assert!(o.view.text.is_empty() && o.content.is_empty());
            }
        }
    }
}

#[test]
fn klartext_landet_nicht_auf_der_platte() {
    use mailkern::store::{self, Db, NewMessage, RemoteFolder, SpecialUse, VaultDb};
    use std::sync::Arc;
    let l = leute();
    let tmp = tempfile::tempdir().unwrap();
    let vault = Arc::new(
        tresor::Vault::create(
            &tmp.path().join("t"),
            &testserver::random_secret(),
            tresor::KdfParams::RECOMMENDED,
        )
        .unwrap(),
    );
    let db = VaultDb::new(vault.clone()).unwrap();
    let s = |h: &str| mailkern::account::Server {
        host: h.into(),
        port: 993,
        security: mailkern::account::Security::Tls,
    };
    let acc = db
        .run(|c| {
            mailkern::account::create(
                c,
                mailkern::account::NewAccount {
                    name: "Alice".into(),
                    email: "alice@example.org".into(),
                    username: "alice".into(),
                    imap: s("imap.example.org"),
                    smtp: s("smtp.example.org"),
                },
            )
        })
        .unwrap();
    db.run(|c| {
        store::sync_folders(
            c,
            &acc.id,
            &[RemoteFolder {
                name: "INBOX".into(),
                delimiter: None,
                special_use: Some(SpecialUse::Inbox),
                selectable: true,
            }],
        )
    })
    .unwrap();
    let folder = db.run(|c| store::local_folders(c, &acc.id)).unwrap()[0].id;
    db.run(|c| store::set_uidvalidity(c, &acc.id, folder, 1))
        .unwrap();
    let ct = message::encrypt(
        &innen(Some("Geheimer Betreff"), KANARIE),
        &[oeffentlich(&l.alice)],
        None,
    )
    .unwrap();
    let raw = verschluesselt("Bob <bob@example.org>", &ct);
    db.run(|c| {
        store::insert_messages(
            c,
            &acc.id,
            folder,
            1,
            vec![NewMessage {
                uid: 1,
                flags: String::new(),
                size: raw.len() as u32,
                internal_date: None,
                raw: Some(raw.clone()),
                header: None,
            }],
        )
    })
    .unwrap();
    // Lesen (wie die App): entschlüsseln im Arbeitsspeicher.
    let id = db
        .run(|c| store::list_messages(c, &acc.id, folder, 0, 10))
        .unwrap()[0]
        .id;
    let gespeichert = db
        .run(|c| store::message_raw(c, &acc.id, id))
        .unwrap()
        .unwrap();
    let o = pgpmime::open(&gespeichert, std::slice::from_ref(&l.alice), &bekannte(&l)).unwrap();
    assert!(o.view.text.contains(KANARIE));
    drop(o);
    // Weder in der Datenbank-Zusammenfassung noch auf der Platte steht Klartext.
    let liste = db
        .run(|c| store::list_messages(c, &acc.id, folder, 0, 10))
        .unwrap();
    assert_eq!(liste[0].subject, "...");
    vault.lock();
    for f in std::fs::read_dir(vault.dir()).unwrap() {
        let inhalt = std::fs::read(f.unwrap().path()).unwrap();
        assert!(
            !inhalt
                .windows(KANARIE.len())
                .any(|w| w == KANARIE.as_bytes())
        );
        assert!(!inhalt.windows(16).any(|w| w == b"Geheimer Betreff"));
    }
}
