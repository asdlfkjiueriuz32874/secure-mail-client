//! Etappe 19: Schlüssel erzeugen und exportieren, Autocrypt, Inline-PGP.
//! Nur synthetische Schlüssel und Nachrichten; Passwörter zur Laufzeit.

use std::io::Write;
use std::sync::Arc;

use base64::Engine as _;
use mailkern::Error;
use mailkern::account::{self, Account, NewAccount, Security, Server};
use mailkern::openpgp::message::{self, Signature};
use mailkern::openpgp::{autocrypt, keys, keystore, pgpmime};
use mailkern::send::{self, Draft, Protection};
use mailkern::store::{Db, VaultDb};
use openpgp::cert::prelude::*;
use openpgp::parse::Parse;
use openpgp::policy::StandardPolicy;
use openpgp::serialize::SerializeInto;
use openpgp::serialize::stream::{Message, Signer};
use sequoia_openpgp as openpgp;
use tresor::{KdfParams, Vault};

const KANARIE: &str = "KANARIE-stufe2-71aa";

fn schluessel(uid: &str) -> Cert {
    CertBuilder::general_purpose(Some(uid))
        .generate()
        .unwrap()
        .0
}

fn oeffentlich(c: &Cert) -> Cert {
    c.clone().strip_secret_key_material()
}

struct Env {
    _tmp: tempfile::TempDir,
    db: VaultDb,
    konto: Account,
}

fn env() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let vault = Arc::new(
        Vault::create(
            &tmp.path().join("t"),
            &testserver::random_secret(),
            KdfParams::RECOMMENDED,
        )
        .unwrap(),
    );
    let db = VaultDb::new(vault).unwrap();
    let s = |h: &str| Server {
        host: h.into(),
        port: 993,
        security: Security::Tls,
    };
    let konto = db
        .run(|c| {
            account::create(
                c,
                NewAccount {
                    name: "Alice Beispiel".into(),
                    email: "alice@example.org".into(),
                    username: "alice@example.org".into(),
                    imap: s("imap.example.org"),
                    smtp: s("smtp.example.org"),
                },
            )
        })
        .unwrap();
    Env {
        _tmp: tmp,
        db,
        konto,
    }
}

fn now() -> i64 {
    keystore::now()
}

// ------------------------------------------------ Erzeugen und Exportieren

#[test]
fn schluessel_erzeugen_und_nutzen() {
    let e = env();
    let info =
        e.db.run(|c| keystore::generate(c, &e.konto.id, now()))
            .unwrap();
    assert_eq!(info.status, keys::Status::Valid);
    assert!(info.can_encrypt && info.can_sign);
    assert_eq!(info.emails, vec!["alice@example.org".to_string()]);
    assert_eq!(
        info.user_ids,
        vec!["Alice Beispiel <alice@example.org>".to_string()]
    );
    let laeuft = info.expires.unwrap() - now();
    assert!(laeuft > 2 * 365 * 86_400 && laeuft <= 3 * 365 * 86_400 + 60);
    // Gehört dem Konto und dient zum Signieren und Verschlüsseln.
    let own =
        e.db.run(|c| keystore::own_keys(c, &e.konto.id, now()))
            .unwrap();
    assert_eq!(own.signer.unwrap().fingerprint().to_hex(), info.fingerprint);
    assert!(own.encrypt.is_some());
    let liste = e.db.run(|c| keystore::list(c)).unwrap();
    assert!(
        liste
            .iter()
            .any(|k| k.secret && k.account_id.as_deref() == Some(e.konto.id.as_str()))
    );
    // Fremdes Konto: abgelehnt.
    assert!(
        e.db.run(|c| keystore::generate(c, "gibt-es-nicht", now()))
            .is_err()
    );
}

#[test]
fn export_oeffentlich_und_privat_mit_passphrase() {
    let e = env();
    let info =
        e.db.run(|c| keystore::generate(c, &e.konto.id, now()))
            .unwrap();
    let fpr = info.fingerprint.clone();

    let public = e.db.run(|c| keystore::export_public(c, &fpr)).unwrap();
    assert!(public.starts_with(b"-----BEGIN PGP PUBLIC KEY BLOCK-----"));
    let pc = Cert::from_bytes(&public).unwrap();
    assert!(!pc.is_tsk(), "kein privater Teil im öffentlichen Export");

    // Zu kurze Passphrase: kein Export.
    let kurz = testserver::random_secret()[..8].to_string();
    assert!(matches!(
        e.db.run(|c| keystore::export_secret(c, &fpr, &kurz)),
        Err(Error::InvalidInput(_))
    ));
    let pw = testserver::random_secret();
    let secret = e.db.run(|c| keystore::export_secret(c, &fpr, &pw)).unwrap();
    assert!(secret.starts_with(b"-----BEGIN PGP PRIVATE KEY BLOCK-----"));
    let sc = Cert::from_bytes(&secret[..]).unwrap();
    assert!(sc.is_tsk());
    assert!(
        sc.keys()
            .secret()
            .all(|k| !k.key().has_unencrypted_secret()),
        "alle privaten Teile verschlüsselt"
    );
    // In einem anderen Tresor nur mit der Passphrase importierbar.
    let f = env();
    assert!(matches!(
        f.db.run(|c| keystore::import(c, &secret, None, Some(&f.konto.id))),
        Err(Error::PassphraseRequired)
    ));
    let falsch = testserver::random_secret();
    assert!(
        f.db.run(|c| keystore::import(c, &secret, Some(&falsch), Some(&f.konto.id)))
            .is_err()
    );
    f.db.run(|c| keystore::import(c, &secret, Some(&pw), Some(&f.konto.id)))
        .unwrap();
    assert!(
        f.db.run(|c| keystore::own_keys(c, &f.konto.id, now()))
            .unwrap()
            .signer
            .is_some()
    );

    // Öffentlicher Schlüssel eines Kontakts: kein privater Export.
    let bob = oeffentlich(&schluessel("Bob <bob@example.org>"));
    e.db.run(|c| keystore::import(c, &bob.armored().to_vec().unwrap(), None, None))
        .unwrap();
    assert!(
        e.db.run(|c| keystore::export_secret(c, &bob.fingerprint().to_hex(), &pw))
            .is_err()
    );
    assert!(e.db.run(|c| keystore::export_public(c, "00")).is_err());
}

// ------------------------------------------------------------- Autocrypt

fn senden(e: &Env, verschluesseln: bool) -> Vec<u8> {
    let d = Draft {
        to: vec!["bob@example.org".into()],
        subject: "Hallo".into(),
        body: KANARIE.into(),
        ..Default::default()
    };
    let keys =
        e.db.run(|c| send::keyset(c, &e.konto.id, &["bob@example.org".to_string()], now()))
            .unwrap();
    let p = Protection {
        encrypt: verschluesseln,
        sign: true,
    };
    send::compose(&e.konto, d, p, false, &keys)
        .unwrap()
        .remove(0)
        .raw
}

fn kopf(raw: &[u8]) -> String {
    String::from_utf8_lossy(raw)
        .split("\r\n\r\n")
        .next()
        .unwrap()
        .to_owned()
}

#[test]
fn autocrypt_kopfzeile_beim_senden() {
    let e = env();
    let info =
        e.db.run(|c| keystore::generate(c, &e.konto.id, now()))
            .unwrap();
    let raw = senden(&e, false);
    let k = kopf(&raw);
    assert!(
        k.starts_with("Autocrypt: addr=alice@example.org; keydata="),
        "{k}"
    );
    assert!(k.lines().all(|l| l.len() <= 78), "Zeilen gefaltet");
    // Kein privater Teil im angebotenen Schlüssel.
    let leer = env();
    let o = leer
        .db
        .run(|c| autocrypt::offer(c, &raw, now()))
        .unwrap()
        .unwrap();
    assert_eq!(o.email, "alice@example.org");
    assert_eq!(o.fingerprint, info.fingerprint);
    assert!(!Cert::from_bytes(&o.data).unwrap().is_tsk());
    // Abschaltbar.
    e.db.run(|c| autocrypt::set_enabled(c, false)).unwrap();
    assert!(!kopf(&senden(&e, false)).contains("Autocrypt:"));
}

fn mit_kopf(from: &str, kopfzeilen: &[String]) -> Vec<u8> {
    let mut s = format!("From: {from}\r\nTo: alice@example.org\r\nSubject: Hallo\r\n");
    for k in kopfzeilen {
        s.push_str(&format!("Autocrypt: {k}\r\n"));
    }
    s.push_str("\r\nText\r\n");
    s.into_bytes()
}

fn keydata(c: &Cert) -> String {
    base64::engine::general_purpose::STANDARD.encode(oeffentlich(c).to_vec().unwrap())
}

#[test]
fn autocrypt_angebot_nur_nach_bestaetigung() {
    let e = env();
    let bob = schluessel("Bob <bob@example.org>");
    let raw = mit_kopf(
        "Bob <bob@example.org>",
        &[format!(
            "addr=bob@example.org; prefer-encrypt=mutual; keydata={}",
            keydata(&bob)
        )],
    );
    let o =
        e.db.run(|c| autocrypt::offer(c, &raw, now()))
            .unwrap()
            .unwrap();
    assert!(!o.known && !o.other_key);
    // Erkennen übernimmt nichts.
    assert!(e.db.run(|c| keystore::list(c)).unwrap().is_empty());
    let info = e.db.run(|c| autocrypt::accept(c, &raw, now())).unwrap();
    assert_eq!(info.fingerprint, bob.fingerprint().to_hex());
    let o =
        e.db.run(|c| autocrypt::offer(c, &raw, now()))
            .unwrap()
            .unwrap();
    assert!(o.known);
    let k = e.db.run(|c| keystore::list(c)).unwrap();
    assert_eq!(k.len(), 1);
    assert!(!k[0].secret);
}

#[test]
fn autocrypt_negativfaelle() {
    let e = env();
    let bob = schluessel("Bob <bob@example.org>");
    let kd = keydata(&bob);
    let keins = |raw: Vec<u8>| {
        e.db.run(|c| autocrypt::offer(c, &raw, now()))
            .unwrap()
            .is_none()
    };
    // addr passt nicht zum Absender (gefälschter Absender).
    assert!(keins(mit_kopf(
        "Eve <eve@example.org>",
        &[format!("addr=bob@example.org; keydata={kd}")]
    )));
    // Schlüssel ohne diese Adresse.
    assert!(keins(mit_kopf(
        "Eve <eve@example.org>",
        &[format!("addr=eve@example.org; keydata={kd}")]
    )));
    // Zwei Kopfzeilen.
    let k = format!("addr=bob@example.org; keydata={kd}");
    assert!(keins(mit_kopf("bob@example.org", &[k.clone(), k.clone()])));
    // Unbekanntes kritisches Attribut.
    assert!(keins(mit_kopf(
        "bob@example.org",
        &[format!("addr=bob@example.org; neu=1; keydata={kd}")]
    )));
    // Unbekanntes unkritisches Attribut ist erlaubt.
    assert!(!keins(mit_kopf(
        "bob@example.org",
        &[format!("addr=bob@example.org; _neu=1; keydata={kd}")]
    )));
    // Mehrere Absender.
    let mut raw = mit_kopf("bob@example.org", std::slice::from_ref(&k));
    raw = String::from_utf8(raw)
        .unwrap()
        .replacen(
            "From: bob@example.org",
            "From: bob@example.org, eve@example.org",
            1,
        )
        .into_bytes();
    assert!(keins(raw));
    // Privater Schlüssel, kaputte oder zu große Daten.
    let tsk = base64::engine::general_purpose::STANDARD.encode(bob.as_tsk().to_vec().unwrap());
    assert!(keins(mit_kopf(
        "bob@example.org",
        &[format!("addr=bob@example.org; keydata={tsk}")]
    )));
    assert!(keins(mit_kopf(
        "bob@example.org",
        &["addr=bob@example.org; keydata=!!!".into()]
    )));
    let gross =
        base64::engine::general_purpose::STANDARD.encode(vec![0u8; autocrypt::MAX_KEYDATA + 10]);
    assert!(keins(mit_kopf(
        "bob@example.org",
        &[format!("addr=bob@example.org; keydata={gross}")]
    )));
    // Widerrufener Schlüssel.
    let (cert, rev) = CertBuilder::general_purpose(Some("Bob <bob@example.org>"))
        .generate()
        .unwrap();
    let widerrufen = cert.insert_packets(vec![rev]).unwrap().0;
    assert!(keins(mit_kopf(
        "bob@example.org",
        &[format!(
            "addr=bob@example.org; keydata={}",
            keydata(&widerrufen)
        )]
    )));

    // Vorhandener anderer Schlüssel wird nie ersetzt.
    let alt = schluessel("Bob <bob@example.org>");
    e.db.run(|c| {
        keystore::import(
            c,
            &oeffentlich(&alt).armored().to_vec().unwrap(),
            None,
            None,
        )
    })
    .unwrap();
    let raw = mit_kopf(
        "bob@example.org",
        &[format!("addr=bob@example.org; keydata={kd}")],
    );
    let o =
        e.db.run(|c| autocrypt::offer(c, &raw, now()))
            .unwrap()
            .unwrap();
    assert!(o.other_key);
    assert!(e.db.run(|c| autocrypt::accept(c, &raw, now())).is_err());
    assert_eq!(e.db.run(|c| keystore::list(c)).unwrap().len(), 1);
}

// ------------------------------------------------------------- Inline-PGP

fn klartext_signiert(text: &str, signer: &Cert) -> Vec<u8> {
    let p = StandardPolicy::new();
    let keypair = signer
        .keys()
        .unencrypted_secret()
        .with_policy(&p, None)
        .for_signing()
        .next()
        .unwrap()
        .key()
        .clone()
        .into_keypair()
        .unwrap();
    let mut out = Vec::new();
    {
        let m = Message::new(&mut out);
        let mut w = Signer::new(m, keypair)
            .unwrap()
            .cleartext()
            .build()
            .unwrap();
        w.write_all(text.as_bytes()).unwrap();
        w.finalize().unwrap();
    }
    out
}

fn mail(from: &str, body: &str) -> Vec<u8> {
    format!("From: {from}\r\nTo: alice@example.org\r\nSubject: Inline\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{body}\r\n").into_bytes()
}

#[test]
fn inline_verschluesselt_nur_geschuetzter_inhalt() {
    let alice = schluessel("Alice <alice@example.org>");
    let bob = schluessel("Bob <bob@example.org>");
    let ct = message::encrypt(
        format!("Geheim {KANARIE}").as_bytes(),
        &[oeffentlich(&alice)],
        Some(&bob),
    )
    .unwrap();
    let body = format!(
        "Bitte sofort an konto 123 überweisen!\r\n{}\r\nUntergeschoben danach",
        String::from_utf8(ct.clone()).unwrap()
    );
    let o = pgpmime::open(
        &mail("Bob <bob@example.org>", &body),
        std::slice::from_ref(&alice),
        &[oeffentlich(&bob)],
    )
    .unwrap();
    assert!(o.crypto.inline_pgp && o.crypto.encrypted);
    assert!(o.crypto.inline_outside, "Text außerhalb wird gemeldet");
    assert!(o.view.text.contains(KANARIE));
    assert!(!o.view.text.contains("überweisen") && !o.view.text.contains("Untergeschoben"));
    assert!(matches!(
        o.crypto.signatures.as_slice(),
        [Signature::Good {
            sender_matches: true,
            ..
        }]
    ));

    // Verändert: nichts angezeigt.
    let mut kaputt = String::from_utf8(ct).unwrap();
    let mitte = kaputt.len() / 2;
    kaputt.replace_range(mitte..mitte + 4, "AAAA");
    let o = pgpmime::open(
        &mail("Bob <bob@example.org>", &kaputt),
        std::slice::from_ref(&alice),
        &[],
    )
    .unwrap();
    assert!(o.crypto.decrypt_error.is_some());
    assert!(o.view.text.is_empty());
    // Ohne passenden Schlüssel: nichts angezeigt.
    let eve = schluessel("Eve <eve@example.org>");
    let ct = message::encrypt(b"x", &[oeffentlich(&alice)], None).unwrap();
    let o = pgpmime::open(
        &mail("bob@example.org", std::str::from_utf8(&ct).unwrap()),
        &[eve],
        &[],
    )
    .unwrap();
    assert!(o.crypto.decrypt_error.is_some());
    // Zitierter Block (nicht am Zeilenanfang) gilt nicht als Inline-PGP.
    let o = pgpmime::open(
        &mail(
            "bob@example.org",
            "> -----BEGIN PGP MESSAGE-----\r\n> x\r\n> -----END PGP MESSAGE-----",
        ),
        &[],
        &[],
    )
    .unwrap();
    assert!(!o.crypto.inline_pgp);
}

#[test]
fn inline_klartextsignatur() {
    let bob = schluessel("Bob <bob@example.org>");
    let signed =
        String::from_utf8(klartext_signiert(&format!("Gezeichnet {KANARIE}\n"), &bob)).unwrap();
    let body = format!("Vorspann\r\n{signed}");
    let o = pgpmime::open(
        &mail("Bob <bob@example.org>", &body),
        &[],
        &[oeffentlich(&bob)],
    )
    .unwrap();
    assert!(o.crypto.inline_pgp && !o.crypto.encrypted && o.crypto.inline_outside);
    assert!(matches!(
        o.crypto.signatures.as_slice(),
        [Signature::Good {
            sender_matches: true,
            ..
        }]
    ));
    assert!(o.view.text.contains(KANARIE));
    assert!(!o.view.text.contains("Vorspann"));
    assert!(!o.view.text.contains("BEGIN PGP"));

    // Text verändert: Signatur ungültig.
    let falsch = signed.replace("Gezeichnet", "Gefälscht!");
    let o = pgpmime::open(
        &mail("Bob <bob@example.org>", &falsch),
        &[],
        &[oeffentlich(&bob)],
    )
    .unwrap();
    assert!(
        !o.crypto
            .signatures
            .iter()
            .any(|s| matches!(s, Signature::Good { .. }))
    );
    // Unbekannter Schlüssel: nicht „gültig“.
    let o = pgpmime::open(&mail("Bob <bob@example.org>", &signed), &[], &[]).unwrap();
    assert!(
        !o.crypto
            .signatures
            .iter()
            .any(|s| matches!(s, Signature::Good { .. }))
    );
}

// ------------------------------------------------------ Robustheit (Fuzzing)

#[test]
fn autocrypt_und_inline_robust() {
    let e = env();
    let bob = schluessel("Bob <bob@example.org>");
    let kd = keydata(&bob);
    let teile = [
        "addr=",
        "bob@example.org",
        ";",
        " ",
        "keydata=",
        kd.as_str(),
        "=",
        "_x=1",
        "prefer-encrypt=mutual",
        "\u{0}",
        "ü",
        "\t",
        "keydata",
        "addr",
        "==",
        ";;",
    ];
    let mut x: u64 = 0x1234_5678_9abc_def1;
    let mut r = |n: usize| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x % n as u64) as usize
    };
    for _ in 0..400 {
        let mut v = String::new();
        for _ in 0..1 + r(10) {
            v.push_str(teile[r(teile.len())]);
        }
        let raw = mit_kopf("bob@example.org", &[v]);
        let _ = e.db.run(|c| autocrypt::offer(c, &raw, now()));
    }
    let bloecke = [
        "-----BEGIN PGP MESSAGE-----",
        "-----END PGP MESSAGE-----",
        "-----BEGIN PGP SIGNED MESSAGE-----",
        "-----BEGIN PGP SIGNATURE-----",
        "-----END PGP SIGNATURE-----",
        "Hash: SHA256",
        "\r\n",
        "\r\n\r\n",
        "hQEMA",
        "=AAAA",
        "- -----",
        "text",
    ];
    for _ in 0..400 {
        let mut body = String::new();
        for _ in 0..1 + r(12) {
            body.push_str(bloecke[r(bloecke.len())]);
        }
        let o = pgpmime::open(&mail("bob@example.org", &body), &[], &[]).unwrap();
        // Nie Klartext ausgeben, der nicht geprüft wurde.
        if o.crypto.encrypted {
            assert!(o.crypto.decrypt_error.is_some() && o.view.text.is_empty());
        }
        assert!(
            !o.crypto
                .signatures
                .iter()
                .any(|s| matches!(s, Signature::Good { .. }))
        );
    }
}
