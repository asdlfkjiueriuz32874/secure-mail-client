//! Verschlüsselt und signiert senden (PGP/MIME, RFC 3156; Header-Schutz,
//! RFC 9788). Nur synthetische Schlüssel und Adressen; Schlüssel je Lauf neu.

use std::sync::Arc;

use mailkern::Error;
use mailkern::account::{self, Account, NewAccount, Security, Server};
use mailkern::openpgp::keystore::{self, KeyProblem, OwnKeys, RecipientKey};
use mailkern::openpgp::message::Signature;
use mailkern::openpgp::outgoing::OBSCURED_SUBJECT;
use mailkern::openpgp::pgpmime;
use mailkern::send::{self, Draft, KeySet, Outgoing, Protection};
use mailkern::store::{Db, VaultDb};
use openpgp::cert::prelude::*;
use openpgp::serialize::SerializeInto;
use sequoia_openpgp as openpgp;
use tresor::{KdfParams, Vault};

const KANARIE: &str = "KANARIE-geheim-7c41";
const BETREFF: &str = "Vertraulicher Betreff 93f";

fn schluessel(uid: &str) -> Cert {
    CertBuilder::general_purpose(Some(uid))
        .generate()
        .unwrap()
        .0
}

fn oeffentlich(c: &Cert) -> Cert {
    c.clone().strip_secret_key_material()
}

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!(
        "{}/tests/fixtures/pgp/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

fn enthaelt(hay: &[u8], s: &str) -> bool {
    hay.windows(s.len()).any(|w| w == s.as_bytes())
}

struct Env {
    _tmp: tempfile::TempDir,
    vault: Arc<Vault>,
    db: VaultDb,
    konto: Account,
    alice: Cert,
    bob: Cert,
    carol: Cert,
    dave: Cert,
}

fn server(h: &str) -> Server {
    Server {
        host: h.into(),
        port: 465,
        security: Security::Tls,
    }
}

fn konto_anlegen(db: &VaultDb, name: &str, email: &str) -> Account {
    db.run(|c| {
        account::create(
            c,
            NewAccount {
                name: name.into(),
                email: email.into(),
                username: email.into(),
                imap: server("imap.example.org"),
                smtp: server("smtp.example.org"),
            },
        )
    })
    .unwrap()
}

fn import(db: &VaultDb, data: &[u8], acc: Option<&str>) {
    let r = db.run(|c| keystore::import(c, data, None, acc)).unwrap();
    assert!(
        r.iter()
            .all(|x| x.action != keystore::ImportAction::Rejected),
        "Import abgelehnt"
    );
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
    let db = VaultDb::new(vault.clone()).unwrap();
    let konto = konto_anlegen(&db, "Alice", "alice@example.org");
    let alice = schluessel("Alice <alice@example.org>");
    let bob = schluessel("Bob <bob@example.org>");
    let carol = schluessel("Carol <carol@example.org>");
    let dave = schluessel("Dave <dave@example.org>");
    import(
        &db,
        &alice.as_tsk().armored().to_vec().unwrap(),
        Some(&konto.id),
    );
    for c in [&bob, &carol, &dave] {
        import(&db, &oeffentlich(c).armored().to_vec().unwrap(), None);
    }
    Env {
        _tmp: tmp,
        vault,
        db,
        konto,
        alice,
        bob,
        carol,
        dave,
    }
}

fn entwurf(to: &[&str], cc: &[&str], bcc: &[&str]) -> Draft {
    let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect();
    Draft {
        to: v(to),
        cc: v(cc),
        bcc: v(bcc),
        subject: BETREFF.into(),
        body: format!("Hallo,\n{KANARIE}\nFrom here on: Ende   \n"),
        ..Default::default()
    }
}

const VOLL: Protection = Protection {
    encrypt: true,
    sign: true,
};

impl Env {
    fn publics(&self) -> Vec<Cert> {
        self.db.run(|c| keystore::public_keys(c)).unwrap()
    }

    fn senden(&self, d: Draft, p: Protection, antwort: bool) -> mailkern::Result<Vec<Outgoing>> {
        let alle: Vec<String> = d.to.iter().chain(&d.cc).chain(&d.bcc).cloned().collect();
        let emails = send::recipient_emails(&alle);
        let keys = self
            .db
            .run(|c| send::keyset(c, &self.konto.id, &emails, keystore::now()))?;
        send::compose(&self.konto, d, p, antwort, &keys)
    }

    fn oeffnen(&self, raw: &[u8], wer: &Cert) -> pgpmime::Opened {
        pgpmime::open(raw, std::slice::from_ref(wer), &self.publics()).unwrap()
    }
}

fn kopf(raw: &[u8]) -> String {
    let s = String::from_utf8_lossy(raw);
    s.split("\r\n\r\n").next().unwrap().to_owned()
}

// ------------------------------------------------------------- Normalfälle

#[test]
fn verschluesselt_und_signiert_rundlauf() {
    let e = env();
    // Konto mit „Betreff verschlüsseln“: außen nur [...].
    e.db.run(|c| mailkern::account::set_protect_subject(c, &e.konto.id, true))
        .unwrap();
    let out = e
        .senden(
            entwurf(&["Bob <bob@example.org>"], &["carol@example.org"], &[]),
            VOLL,
            false,
        )
        .unwrap();
    assert_eq!(out.len(), 1);
    let o = &out[0];
    assert!(o.store_copy);
    assert_eq!(o.env_to, vec!["bob@example.org", "carol@example.org"]);
    assert_eq!(
        o.subject, BETREFF,
        "Postausgang im Tresor zeigt den echten Betreff"
    );

    // Außen: kein Klartext, neutraler Betreff, PGP/MIME.
    assert!(!enthaelt(&o.raw, KANARIE));
    assert!(!enthaelt(&o.raw, BETREFF));
    let k = kopf(&o.raw);
    assert!(k.contains(&format!("Subject: {OBSCURED_SUBJECT}")));
    assert!(k.contains("multipart/encrypted"));
    assert!(k.contains("protocol=\"application/pgp-encrypted\""));

    // Bob, Carol und Alice (Kopie in „Gesendet“) können lesen.
    for wer in [&e.bob, &e.carol, &e.alice] {
        let m = e.oeffnen(&o.raw, wer);
        assert!(m.crypto.encrypted);
        assert!(m.crypto.decrypt_error.is_none());
        assert!(m.view.text.contains(KANARIE));
        assert!(
            m.view.text.contains("From here on: Ende   "),
            "Text unverändert"
        );
        assert_eq!(m.view.subject, BETREFF);
        assert!(m.crypto.protected_subject);
        assert!(matches!(
            m.crypto.signatures.as_slice(),
            [Signature::Good {
                sender_matches: true,
                ..
            }]
        ));
        // Innen: Header-Schutz nach RFC 9788.
        let innen = String::from_utf8_lossy(&m.content).to_string();
        assert!(innen.contains("hp=\"cipher\""));
        assert!(innen.contains(&format!("HP-Outer: Subject: {OBSCURED_SUBJECT}")));
        assert!(innen.contains(&format!("Subject: {BETREFF}")));
    }
}

#[test]
fn betreff_standardmaessig_aussen_sichtbar() {
    let e = env();
    assert!(
        !e.db
            .run(|c| mailkern::account::protect_subject(c, &e.konto.id))
            .unwrap()
    );
    let out = e
        .senden(entwurf(&["bob@example.org"], &[], &[]), VOLL, false)
        .unwrap();
    let o = &out[0];
    // Außen: voller Betreff, Inhalt weiter verschlüsselt.
    let k = kopf(&o.raw);
    assert!(k.contains(&format!("Subject: {BETREFF}")));
    assert!(!k.contains(OBSCURED_SUBJECT));
    assert!(k.contains("multipart/encrypted"));
    assert!(!enthaelt(&o.raw, KANARIE));
    // Innen: Betreff und Text unverändert, HP-Outer nennt den sichtbaren Betreff.
    let m = e.oeffnen(&o.raw, &e.bob);
    assert!(m.crypto.encrypted);
    assert!(m.view.text.contains(KANARIE));
    assert_eq!(m.view.subject, BETREFF);
    let innen = String::from_utf8_lossy(&m.content).to_string();
    assert!(innen.contains("hp=\"cipher\""));
    assert!(innen.contains(&format!("HP-Outer: Subject: {BETREFF}")));
    assert!(innen.contains(&format!("Subject: {BETREFF}")));
}

#[test]
fn betreff_verbergen_umschalten() {
    let e = env();
    let senden = || {
        e.senden(entwurf(&["bob@example.org"], &[], &[]), VOLL, false)
            .unwrap()
            .remove(0)
    };
    e.db.run(|c| mailkern::account::set_protect_subject(c, &e.konto.id, true))
        .unwrap();
    let k = kopf(&senden().raw);
    assert!(k.contains(&format!("Subject: {OBSCURED_SUBJECT}")));
    assert!(!k.contains(BETREFF));
    e.db.run(|c| mailkern::account::set_protect_subject(c, &e.konto.id, false))
        .unwrap();
    assert!(kopf(&senden().raw).contains(&format!("Subject: {BETREFF}")));
    // Unbekanntes Konto: Fehler, keine stille Änderung.
    assert!(
        e.db.run(|c| mailkern::account::set_protect_subject(c, "gibt-es-nicht", true))
            .is_err()
    );
}

#[test]
fn unverschluesselt_bleibt_unveraendert_bei_betreff_option() {
    let e = env();
    e.db.run(|c| mailkern::account::set_protect_subject(c, &e.konto.id, true))
        .unwrap();
    let out = e
        .senden(
            entwurf(&["unbekannt@example.org"], &[], &[]),
            Protection::default(),
            false,
        )
        .unwrap();
    let k = kopf(&out[0].raw);
    assert!(k.contains(&format!("Subject: {BETREFF}")));
    assert!(!k.contains(OBSCURED_SUBJECT));
}

#[test]
fn nur_verschluesselt_ohne_signatur() {
    let e = env();
    let out = e
        .senden(
            entwurf(&["bob@example.org"], &[], &[]),
            Protection {
                encrypt: true,
                sign: false,
            },
            false,
        )
        .unwrap();
    let m = e.oeffnen(&out[0].raw, &e.bob);
    assert!(m.view.text.contains(KANARIE));
    assert!(m.crypto.signatures.is_empty());
}

#[test]
fn nur_signiert_rundlauf() {
    let e = env();
    let out = e
        .senden(
            entwurf(&["unbekannt@example.org"], &[], &[]),
            Protection {
                encrypt: false,
                sign: true,
            },
            false,
        )
        .unwrap();
    let raw = &out[0].raw;
    let k = kopf(raw);
    assert!(k.contains("multipart/signed"));
    assert!(k.contains("micalg=\"pgp-sha512\""));
    assert!(
        !k.contains(OBSCURED_SUBJECT),
        "Nur signiert: Betreff bleibt sichtbar"
    );
    // 7 bit und CRLF, damit der Transport die signierten Bytes nicht ändert.
    assert!(raw.is_ascii());
    assert!(
        raw.iter()
            .enumerate()
            .all(|(i, &b)| b != b'\n' || (i > 0 && raw[i - 1] == b'\r'))
    );
    assert!(
        enthaelt(raw, "=46rom here"),
        "„From “ am Zeilenanfang kodiert"
    );
    let m = pgpmime::open(raw, &[], &e.publics()).unwrap();
    assert!(m.view.text.contains(KANARIE));
    assert!(m.view.text.contains("From here on: Ende   "));
    assert!(matches!(
        m.crypto.signatures.as_slice(),
        [Signature::Good {
            sender_matches: true,
            ..
        }]
    ));
}

#[test]
fn unverschluesselt_wie_bisher() {
    let e = env();
    let out = e
        .senden(
            entwurf(&["x@example.org"], &[], &[]),
            Protection::default(),
            false,
        )
        .unwrap();
    assert!(kopf(&out[0].raw).contains("Content-Type: text/plain"));
    assert!(enthaelt(&out[0].raw, KANARIE));
}

#[test]
fn message_id_ohne_rechnernamen() {
    let e = env();
    let out = e
        .senden(entwurf(&["bob@example.org"], &[], &[]), VOLL, false)
        .unwrap();
    let k = kopf(&out[0].raw);
    let id = k
        .lines()
        .find(|l| l.starts_with("Message-ID:"))
        .expect("Message-ID");
    assert!(id.ends_with("@example.org>"), "{id}");
}

// ------------------------------------------------------------- Bcc

#[test]
fn bcc_erhaelt_eigene_kopie() {
    let e = env();
    let out = e
        .senden(
            entwurf(&["bob@example.org"], &[], &["Dave <dave@example.org>"]),
            VOLL,
            false,
        )
        .unwrap();
    assert_eq!(out.len(), 2);
    let (haupt, kopie) = (&out[0], &out[1]);
    assert_eq!(haupt.env_to, vec!["bob@example.org"]);
    assert!(haupt.store_copy);
    assert_eq!(kopie.env_to, vec!["dave@example.org"]);
    assert!(!kopie.store_copy, "Bcc-Kopie nicht doppelt in „Gesendet“");

    // Hauptnachricht: Dave kann sie nicht entschlüsseln, also steht sein
    // Schlüssel nicht darin; Bob sieht Dave nirgends.
    let m = e.oeffnen(&haupt.raw, &e.dave);
    assert!(m.crypto.decrypt_error.is_some());
    let m = e.oeffnen(&haupt.raw, &e.bob);
    assert!(!enthaelt(&m.content, "dave@example.org"));
    assert!(!enthaelt(&haupt.raw, "dave@example.org"));

    // Bcc-Kopie: Dave liest sie mit gültiger Signatur; Bob kann sie nicht lesen.
    let m = e.oeffnen(&kopie.raw, &e.dave);
    assert!(m.view.text.contains(KANARIE));
    assert!(
        !enthaelt(&m.content, "dave@example.org"),
        "Bcc nicht im Kopf"
    );
    assert!(matches!(
        m.crypto.signatures.as_slice(),
        [Signature::Good { .. }]
    ));
    assert!(e.oeffnen(&kopie.raw, &e.bob).crypto.decrypt_error.is_some());
}

#[test]
fn nur_bcc_legt_eine_kopie_ab() {
    let e = env();
    let out = e
        .senden(
            entwurf(&[], &[], &["dave@example.org", "carol@example.org"]),
            VOLL,
            false,
        )
        .unwrap();
    assert_eq!(out.len(), 2);
    assert_eq!(out.iter().filter(|o| o.store_copy).count(), 1);
    // Die abgelegte Kopie kann Alice selbst lesen.
    let m = e.oeffnen(&out[0].raw, &e.alice);
    assert!(m.view.text.contains(KANARIE));
}

// ------------------------------------------------------------- Negativfälle

#[test]
fn fehlender_schluessel_sperrt_versand() {
    let e = env();
    let r = e.senden(
        entwurf(&["bob@example.org"], &["fremd@example.org"], &[]),
        VOLL,
        false,
    );
    match r {
        Err(Error::RecipientKeys(a)) => assert_eq!(a, "fremd@example.org"),
        other => panic!("erwartet RecipientKeys, war {:?}", other.map(|v| v.len())),
    }
}

#[test]
fn bcc_ohne_schluessel_sperrt_versand() {
    let e = env();
    let r = e.senden(
        entwurf(&["bob@example.org"], &[], &["fremd@example.org"]),
        VOLL,
        false,
    );
    assert!(matches!(r, Err(Error::RecipientKeys(a)) if a == "fremd@example.org"));
}

#[test]
fn widerrufene_abgelaufene_und_schwache_schluessel_sperren() {
    let e = env();
    for f in [
        "widerrufen.asc",
        "abgelaufen.asc",
        "rsa1024.asc",
        "nur-signieren.asc",
    ] {
        let r =
            e.db.run(|c| keystore::import(c, &fixture(f), None, None))
                .unwrap();
        assert_eq!(r.len(), 1);
    }
    let adressen: Vec<String> = [
        "widerrufen@example.org",
        "abgelaufen@example.org",
        "schwach@example.org",
        "nur-signieren@example.org",
        "niemand@example.org",
        "Bob <bob@example.org>",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let check =
        e.db.run(|c| send::check_keys(c, &e.konto.id, &adressen, keystore::now()))
            .unwrap();
    assert!(check.can_encrypt && check.can_sign);
    let p = |mail: &str| -> Option<KeyProblem> {
        check
            .recipients
            .iter()
            .find(|r| r.email == mail)
            .unwrap()
            .problem
    };
    assert_eq!(p("widerrufen@example.org"), Some(KeyProblem::Revoked));
    assert_eq!(p("abgelaufen@example.org"), Some(KeyProblem::Expired));
    assert_eq!(p("schwach@example.org"), Some(KeyProblem::Weak));
    assert_eq!(
        p("nur-signieren@example.org"),
        Some(KeyProblem::NoEncryption)
    );
    assert_eq!(p("niemand@example.org"), Some(KeyProblem::Missing));
    assert_eq!(p("bob@example.org"), None);

    for a in [
        "widerrufen@example.org",
        "abgelaufen@example.org",
        "schwach@example.org",
        "nur-signieren@example.org",
    ] {
        let r = e.senden(entwurf(&["bob@example.org", a], &[], &[]), VOLL, false);
        assert!(
            matches!(&r, Err(Error::RecipientKeys(x)) if x == a),
            "{a} muss den Versand sperren"
        );
    }
}

#[test]
fn widerruf_nach_pruefung_sperrt_beim_senden() {
    // Schlüsselwechsel zwischen Anzeige und Senden: Der Kern prüft beim
    // Senden erneut.
    let e = env();
    let adressen = vec!["bob@example.org".to_string()];
    let check =
        e.db.run(|c| send::check_keys(c, &e.konto.id, &adressen, keystore::now()))
            .unwrap();
    assert_eq!(check.recipients[0].problem, None);
    let rev = e
        .bob
        .revoke(
            &mut e
                .bob
                .primary_key()
                .key()
                .clone()
                .parts_into_secret()
                .unwrap()
                .into_keypair()
                .unwrap(),
            openpgp::types::ReasonForRevocation::KeyCompromised,
            b"Test",
        )
        .unwrap();
    let widerrufen = oeffentlich(&e.bob.clone().insert_packets([rev]).unwrap().0);
    import(&e.db, &widerrufen.armored().to_vec().unwrap(), None);
    let r = e.senden(entwurf(&["bob@example.org"], &[], &[]), VOLL, false);
    assert!(matches!(r, Err(Error::RecipientKeys(_))));
}

#[test]
fn ohne_eigenen_schluessel_kein_schutz() {
    let e = env();
    let anderes = konto_anlegen(&e.db, "Ohne", "ohne@example.org");
    let emails = vec!["bob@example.org".to_string()];
    let keys =
        e.db.run(|c| send::keyset(c, &anderes.id, &emails, keystore::now()))
            .unwrap();
    assert!(
        keys.own.signer.is_none() && keys.own.encrypt.is_none(),
        "Kontotrennung"
    );
    for p in [
        VOLL,
        Protection {
            encrypt: false,
            sign: true,
        },
        Protection {
            encrypt: true,
            sign: false,
        },
    ] {
        let r = send::compose(
            &anderes,
            entwurf(&["bob@example.org"], &[], &[]),
            p,
            false,
            &keys,
        );
        assert!(matches!(r, Err(Error::NoOwnKey)));
    }
}

#[test]
fn antwort_auf_verschluesselte_nachricht_nur_verschluesselt() {
    let e = env();
    for p in [
        Protection::default(),
        Protection {
            encrypt: false,
            sign: true,
        },
    ] {
        let r = e.senden(entwurf(&["fremd@example.org"], &[], &[]), p, true);
        assert!(matches!(r, Err(Error::ProtectedReply)));
    }
    // Verschlüsselt ist sie zulässig.
    assert!(
        e.senden(entwurf(&["bob@example.org"], &[], &[]), VOLL, true)
            .is_ok()
    );
}

#[test]
fn veraenderte_signierte_nachricht_ist_ungueltig() {
    let e = env();
    let out = e
        .senden(
            entwurf(&["bob@example.org"], &[], &[]),
            Protection {
                encrypt: false,
                sign: true,
            },
            false,
        )
        .unwrap();
    let mut raw = out[0].raw.clone();
    let pos = raw
        .windows(KANARIE.len())
        .position(|w| w == KANARIE.as_bytes())
        .unwrap();
    raw[pos] = b'X';
    let m = pgpmime::open(&raw, &[], &e.publics()).unwrap();
    assert!(matches!(
        m.crypto.signatures.as_slice(),
        [Signature::Bad { .. }]
    ));
}

#[test]
fn rueckfall_unverschluesselt_an_alle() {
    // Entscheidung des Inhabers (AGENTS.md Abschn. 8): Fehlt ein Schlüssel,
    // sendet die Oberfläche unverschlüsselt und signiert, eine Nachricht an alle.
    let e = env();
    let out = e
        .senden(
            entwurf(
                &["bob@example.org", "fremd@example.org"],
                &[],
                &["dave@example.org"],
            ),
            Protection {
                encrypt: false,
                sign: true,
            },
            false,
        )
        .unwrap();
    assert_eq!(out.len(), 1, "eine Nachricht für alle");
    let o = &out[0];
    assert!(o.store_copy);
    assert_eq!(
        o.env_to,
        vec!["bob@example.org", "fremd@example.org", "dave@example.org"]
    );
    assert!(!enthaelt(&o.raw, "dave@example.org"), "Bcc nur im Umschlag");
    let m = pgpmime::open(&o.raw, &[], &e.publics()).unwrap();
    assert!(!m.crypto.encrypted);
    assert!(m.view.text.contains(KANARIE));
    assert!(matches!(
        m.crypto.signatures.as_slice(),
        [Signature::Good { .. }]
    ));
    // Bei einer Antwort auf eine verschlüsselte Nachricht gibt es keinen Rückfall.
    let r = e.senden(
        entwurf(&["bob@example.org", "fremd@example.org"], &[], &[]),
        Protection {
            encrypt: false,
            sign: true,
        },
        true,
    );
    assert!(matches!(r, Err(Error::ProtectedReply)));
}

// ------------------------------------------------------------- Antworten

#[test]
fn antwortvorlage_aus_entschluesseltem_inhalt() {
    let e = env();
    // Bob schreibt Alice verschlüsselt.
    let bob_konto = Account {
        id: "bob".into(),
        name: "Bob".into(),
        email: "bob@example.org".into(),
        username: "bob".into(),
        imap: server("imap.example.org"),
        smtp: server("smtp.example.org"),
    };
    let keys = KeySet {
        own: OwnKeys {
            signer: Some(e.bob.clone()),
            encrypt: Some(oeffentlich(&e.bob)),
        },
        recipients: vec![(
            RecipientKey {
                email: "alice@example.org".into(),
                fingerprint: Some(e.alice.fingerprint().to_hex()),
                problem: None,
            },
            Some(oeffentlich(&e.alice)),
        )],
        autocrypt: false,
        protect_subject: true,
    };
    let raw = send::compose(
        &bob_konto,
        entwurf(&["alice@example.org"], &[], &[]),
        VOLL,
        false,
        &keys,
    )
    .unwrap()
    .remove(0)
    .raw;
    assert!(pgpmime::is_encrypted(&raw));

    let secrets = e.db.run(|c| keystore::secret_keys(c, &e.konto.id)).unwrap();
    let info = pgpmime::reply_info(&raw, &secrets, &e.publics()).unwrap();
    assert!(info.encrypted);
    assert_eq!(info.subject, format!("Re: {BETREFF}"));
    assert!(info.quote.contains(&format!("> {KANARIE}")));
    assert!(info.message_id.is_some());
    assert_eq!(info.reply_to, vec!["bob@example.org"]);

    // Ohne passenden Schlüssel keine Vorlage (und kein Zitat aus dem Geheimtext).
    assert!(matches!(
        pgpmime::reply_info(&raw, &[], &e.publics()),
        Err(Error::Decryption)
    ));
    // Unverschlüsselte Nachricht: keine Schutzpflicht.
    let klar = send::build(&bob_konto, entwurf(&["alice@example.org"], &[], &[])).unwrap();
    assert!(!pgpmime::is_encrypted(&klar.raw));
    let info = pgpmime::reply_info(&klar.raw, &secrets, &e.publics()).unwrap();
    assert!(!info.encrypted);
}

// ------------------------------------------------------------- Tresor

#[test]
fn postausgang_ohne_klartext_und_alles_oder_nichts() {
    let e = env();
    // Mit „Betreff verschlüsseln“ steht auch der Betreff nirgends im Klartext.
    e.db.run(|c| mailkern::account::set_protect_subject(c, &e.konto.id, true))
        .unwrap();
    let out = e
        .senden(
            entwurf(&["bob@example.org"], &[], &["dave@example.org"]),
            VOLL,
            false,
        )
        .unwrap();
    let ids =
        e.db.run(|c| send::enqueue_all(c, &e.konto.id, &out))
            .unwrap();
    assert_eq!(ids.len(), 2);
    let rohe: Vec<(Vec<u8>, bool)> =
        e.db.run(|c| {
            let mut st = c.prepare("SELECT raw, sent_copy FROM outbox ORDER BY id")?;
            let v = st
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(v)
        })
        .unwrap();
    for (raw, _) in &rohe {
        assert!(!enthaelt(raw, KANARIE));
        assert!(!enthaelt(raw, BETREFF));
    }
    assert_eq!(
        rohe.iter().map(|(_, c)| *c).collect::<Vec<_>>(),
        vec![false, true],
        "nur die Hauptnachricht wartet auf die Ablage in „Gesendet“"
    );

    // Sperre vor dem Ablegen: Die alte Sitzung legt nichts mehr ab.
    e.vault.lock();
    assert!(
        e.db.run(|c| send::enqueue_all(c, &e.konto.id, &out))
            .is_err()
    );
    // Auf der Platte steht kein Klartext.
    for f in std::fs::read_dir(e.vault.dir()).unwrap() {
        let inhalt = std::fs::read(f.unwrap().path()).unwrap();
        assert!(!enthaelt(&inhalt, KANARIE));
        assert!(!enthaelt(&inhalt, BETREFF));
    }
}

// ------------------------------------- Mehrteilig (Einladungsantwort, Etappe 10)

#[test]
fn kalenderantwort_verschluesselt_und_signiert_rundlauf() {
    let e = env();
    let mut d = entwurf(&["bob@example.org"], &[], &[]);
    d.calendar = Some(send::CalendarPart {
        method: "REPLY",
        data: format!(
            "BEGIN:VCALENDAR\r\nMETHOD:REPLY\r\nX-KANARIE:{KANARIE}\r\nEND:VCALENDAR\r\n"
        ),
    });
    let out = e.senden(d.clone(), VOLL, false).unwrap();
    assert!(
        !enthaelt(&out[0].raw, KANARIE),
        "Kalenderteil nur verschlüsselt"
    );
    let m = e.oeffnen(&out[0].raw, &e.bob);
    assert!(m.crypto.decrypt_error.is_none());
    assert!(matches!(
        m.crypto.signatures.as_slice(),
        [Signature::Good { .. }]
    ));
    let innen = String::from_utf8_lossy(&m.content).to_string();
    assert!(innen.contains("multipart/alternative"));
    assert!(innen.contains("hp=\"cipher\""));
    assert!(innen.contains("text/calendar; charset=utf-8; method=REPLY"));
    assert!(m.view.text.contains(KANARIE));

    // Nur signiert: Signatur über den mehrteiligen Inhalt gültig.
    let out = e
        .senden(
            d,
            Protection {
                encrypt: false,
                sign: true,
            },
            false,
        )
        .unwrap();
    let m = e.oeffnen(&out[0].raw, &e.bob);
    assert!(matches!(
        m.crypto.signatures.as_slice(),
        [Signature::Good { .. }]
    ));
}

// ------------------------------------------------- HTML-Nachricht (Etappe 11)

#[test]
fn html_nachricht_verschluesselt_rundlauf() {
    let e = env();
    let mut d = entwurf(&["bob@example.org"], &[], &[]);
    d.html = Some(format!(
        "<p>Hallo <strong>{KANARIE}</strong></p><blockquote><p>Zitat</p></blockquote><script>alert(1)</script>"
    ));
    let out = e.senden(d, VOLL, false).unwrap();
    assert!(!enthaelt(&out[0].raw, KANARIE), "HTML nur verschlüsselt");
    assert!(
        !enthaelt(&out[0].raw, "text/html"),
        "Aufbau außen nicht sichtbar"
    );
    let m = e.oeffnen(&out[0].raw, &e.bob);
    assert!(m.crypto.decrypt_error.is_none());
    assert!(matches!(
        m.crypto.signatures.as_slice(),
        [Signature::Good { .. }]
    ));
    let innen = String::from_utf8_lossy(&m.content).to_string();
    assert!(innen.contains("multipart/alternative"));
    assert!(innen.contains("text/html"));
    assert!(!innen.contains("<script"), "im Kern bereinigt");
    // Textfassung aus dem bereinigten HTML, Zitat mit „> “.
    assert!(m.view.text.contains(&format!("Hallo {KANARIE}")));
    assert!(m.view.text.contains("> Zitat"));
}

#[test]
fn html_antwort_auf_verschluesselte_nachricht_nur_verschluesselt() {
    let e = env();
    let mut d = entwurf(&["bob@example.org"], &[], &[]);
    d.html = Some("<blockquote><p>geheimes Zitat</p></blockquote>".into());
    let r = e.senden(d, Protection::default(), true);
    assert!(matches!(r, Err(Error::ProtectedReply)));
}

// ------------------------------------------- Auto-Verschlüsselung (Etappe 12)

#[test]
fn schluesselwahl_alle_einige_abgelaufen() {
    let e = env();
    let jetzt = keystore::now();
    let pruefen = |adr: &[&str]| {
        let v: Vec<String> = adr.iter().map(|s| s.to_string()).collect();
        e.db.run(|c| send::check_keys(c, &e.konto.id, &v, jetzt))
            .unwrap()
    };
    // Alle mit Schlüssel: alle ohne Problem.
    let k = pruefen(&["bob@example.org", "Carol <carol@example.org>"]);
    assert!(k.can_encrypt && k.recipients.iter().all(|r| r.problem.is_none()));
    // Einer ohne Schlüssel: genau dieser wird genannt.
    let k = pruefen(&["bob@example.org", "neu@example.org"]);
    let fehlt: Vec<_> = k
        .recipients
        .iter()
        .filter(|r| r.problem.is_some())
        .map(|r| r.email.as_str())
        .collect();
    assert_eq!(fehlt, ["neu@example.org"]);
    // Kern verschlüsselt dann nicht still: Versand mit Verschlüsselung scheitert.
    let r = e.senden(
        entwurf(&["bob@example.org", "neu@example.org"], &[], &[]),
        VOLL,
        false,
    );
    assert!(matches!(r, Err(Error::RecipientKeys(ref m)) if m == "neu@example.org"));
    // Abgelaufener Schlüssel ist gekennzeichnet.
    let alt = CertBuilder::general_purpose(Some("Eve <eve@example.org>"))
        .set_creation_time(
            std::time::UNIX_EPOCH + std::time::Duration::from_secs((jetzt - 10 * 86400) as u64),
        )
        .set_validity_period(std::time::Duration::from_secs(86400))
        .generate()
        .unwrap()
        .0;
    import(&e.db, &oeffentlich(&alt).armored().to_vec().unwrap(), None);
    let k = pruefen(&["eve@example.org"]);
    assert_eq!(k.recipients[0].problem, Some(KeyProblem::Expired));
}

#[test]
fn mehrere_schluessel_je_adresse_neuester_gueltiger() {
    let e = env();
    let jetzt = keystore::now();
    // Älterer, gültiger zweiter Schlüssel derselben Adresse.
    let zweiter = CertBuilder::general_purpose(Some("Bob <bob@example.org>"))
        .set_creation_time(
            std::time::UNIX_EPOCH + std::time::Duration::from_secs((jetzt - 3600) as u64),
        )
        .generate()
        .unwrap()
        .0;
    // Älterer, abgelaufener Schlüssel derselben Adresse stört nicht.
    let abgelaufen = CertBuilder::general_purpose(Some("Bob <bob@example.org>"))
        .set_creation_time(
            std::time::UNIX_EPOCH + std::time::Duration::from_secs((jetzt - 20 * 86400) as u64),
        )
        .set_validity_period(std::time::Duration::from_secs(86400))
        .generate()
        .unwrap()
        .0;
    for c in [&zweiter, &abgelaufen] {
        import(&e.db, &oeffentlich(c).armored().to_vec().unwrap(), None);
    }
    let k =
        e.db.run(|c| send::check_keys(c, &e.konto.id, &["bob@example.org".into()], jetzt))
            .unwrap();
    assert!(
        e.bob.primary_key().key().creation_time() > zweiter.primary_key().key().creation_time()
    );
    assert_eq!(
        k.recipients[0].fingerprint.as_deref(),
        Some(e.bob.fingerprint().to_hex().as_str()),
        "der neueste gültige Schlüssel"
    );
}

#[test]
fn einstellung_automatisch_verschluesseln() {
    let e = env();
    assert!(e.db.run(|c| send::auto_encrypt(c)).unwrap(), "Standard: an");
    e.db.run(|c| send::set_auto_encrypt(c, false)).unwrap();
    assert!(!e.db.run(|c| send::auto_encrypt(c)).unwrap());
    // Auch ausgeschaltet: Antwort auf verschlüsselte Nachricht nie unverschlüsselt.
    let r = e.senden(
        entwurf(&["bob@example.org"], &[], &[]),
        Protection::default(),
        true,
    );
    assert!(matches!(r, Err(Error::ProtectedReply)));
    e.db.run(|c| send::set_auto_encrypt(c, true)).unwrap();
    assert!(e.db.run(|c| send::auto_encrypt(c)).unwrap());
}

/// Verschlüsselte Nachricht von Bob an Alice mit Anhang (für Weiterleitung).
fn von_bob_mit_anhang(e: &Env) -> Vec<u8> {
    let bob = konto_anlegen(&e.db, "Bob", "bob@example.org");
    import(
        &e.db,
        &e.bob.as_tsk().armored().to_vec().unwrap(),
        Some(&bob.id),
    );
    let mut d = entwurf(&["alice@example.org"], &[], &[]);
    d.attachments = vec![mailkern::mime::Attachment {
        name: "plan.txt".into(),
        mime: "text/plain".into(),
        data: zeroize::Zeroizing::new(format!("Anhang {KANARIE}").into_bytes()),
    }];
    let keys =
        e.db.run(|c| send::keyset(c, &bob.id, &["alice@example.org".into()], keystore::now()))
            .unwrap();
    send::compose(&bob, d, VOLL, false, &keys)
        .unwrap()
        .remove(0)
        .raw
}

#[test]
fn weiterleitung_verschluesselter_nachricht() {
    let e = env();
    let raw = von_bob_mit_anhang(&e);
    assert!(!enthaelt(&raw, KANARIE));
    let secrets = e.db.run(|c| keystore::secret_keys(c, &e.konto.id)).unwrap();
    let info = pgpmime::forward_info(&raw, &secrets, &e.publics()).unwrap();
    assert!(info.encrypted, "Weiterleitung nur verschlüsselt");
    assert_eq!(info.subject, format!("WG: {BETREFF}"));
    assert!(info.quote.contains(&format!("> {KANARIE}")));
    assert!(info.quote.starts_with("> Von: "));
    assert_eq!(info.attachments.len(), 1);
    assert_eq!(info.attachments[0].name, "plan.txt");
    assert!(mailkern::drafts::forward_meta(5, &raw).protected);

    // Anhänge holt der Kern aus dem Klartext; Weiterleitung an Carol
    // verschlüsselt, Anhang dort lesbar, außen nicht.
    let anh = pgpmime::forward_attachments(&raw, &secrets, &e.publics()).unwrap();
    let mut d = entwurf(&["carol@example.org"], &[], &[]);
    d.attachments = anh;
    let out = e.senden(d.clone(), VOLL, true).unwrap();
    assert!(!enthaelt(&out[0].raw, KANARIE));
    let m = e.oeffnen(&out[0].raw, &e.carol);
    let a = mailkern::mime::attachment(&m.content, 0).unwrap();
    assert_eq!(a.name, "plan.txt");
    assert_eq!(&a.data[..], format!("Anhang {KANARIE}").as_bytes());
    // Ohne Verschlüsselung gesperrt (geschütztes Zitat).
    assert!(matches!(
        e.senden(d, Protection::default(), true),
        Err(Error::ProtectedReply)
    ));
    // Fremder Schlüssel kann nicht entschlüsseln: keine Vorlage.
    assert!(pgpmime::forward_info(&raw, std::slice::from_ref(&e.dave), &e.publics()).is_err());
}

#[test]
fn entschluesselte_kopie_mit_echten_schluesseln() {
    use mailkern::decrypted;
    use mailkern::store::{self, NewMessage, RemoteFolder, SpecialUse};
    let e = env();
    let raw = von_bob_mit_anhang(&e);
    let a = e.konto.id.clone();
    e.db.run(|c| {
        store::sync_folders(
            c,
            &a,
            &[RemoteFolder {
                name: "INBOX".into(),
                delimiter: Some("/".into()),
                special_use: Some(SpecialUse::Inbox),
                selectable: true,
            }],
        )
    })
    .unwrap();
    let f = e.db.run(|c| store::local_folders(c, &a)).unwrap()[0].id;
    e.db.run(|c| store::set_uidvalidity(c, &a, f, 1)).unwrap();
    e.db.run(|c| {
        store::insert_messages(
            c,
            &a,
            f,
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
    let suche = |q: &str| {
        e.db.run(|c| mailkern::search::search(c, q, &Default::default()))
            .unwrap()
            .len()
    };
    assert_eq!(suche(KANARIE), 0);
    e.db.run(|c| decrypted::set_enabled(c, true)).unwrap();
    let mut cache = Default::default();
    let n =
        e.db.run(|c| decrypted::process(c, 10, decrypted::open_with_keys(&mut cache)))
            .unwrap();
    assert_eq!(n, 1);
    assert_eq!(suche(KANARIE), 1, "Text der entschlüsselten Kopie");
    assert_eq!(suche("Vertraulicher"), 1, "geschützter Betreff");
    // Rohnachricht bleibt verschlüsselt gespeichert.
    let gespeichert = e.db.run(|c| store::message_raw(c, &a, 1)).unwrap();
    assert!(gespeichert.is_none_or(|r| !enthaelt(&r, KANARIE)));
}
