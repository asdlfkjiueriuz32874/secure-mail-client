//! OpenPGP-Schlüssel: Bewertung, Import, Negativfälle. Nur synthetische Schlüssel.
//! Öffentliche Testschlüssel in `fixtures/pgp` wurden mit GnuPG 2.4 erzeugt
//! (siehe `fixtures/pgp/README.md`); private Schlüssel entstehen je Testlauf.

use std::sync::Arc;

use mailkern::Error;
use mailkern::account::{self, NewAccount, Security, Server};
use mailkern::openpgp::keys::{self, Status};
use mailkern::openpgp::keystore::{self, ImportAction};
use mailkern::store::{Db, VaultDb};
use openpgp::cert::prelude::*;
use openpgp::packet::Packet;
use openpgp::parse::Parse;
use openpgp::serialize::SerializeInto;
use openpgp::types::SignatureType;
use sequoia_openpgp as openpgp;
use tresor::{KdfParams, Vault};

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!(
        "{}/tests/fixtures/pgp/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

fn now() -> i64 {
    keystore::now()
}

/// Erzeugt einen privaten Schlüssel (Ed25519 + X25519), optional mit Passphrase.
fn neuer_schluessel(uid: &str, passphrase: Option<&str>) -> Cert {
    CertBuilder::general_purpose(Some(uid))
        .set_password(passphrase.map(|p| p.into()))
        .generate()
        .unwrap()
        .0
}

fn armored_secret(k: &Cert) -> Vec<u8> {
    k.as_tsk().armored().to_vec().unwrap()
}

struct Env {
    _tmp: tempfile::TempDir,
    db: VaultDb,
    vault: Arc<Vault>,
    account: String,
}

fn konto(db: &VaultDb, name: &str, email: &str) -> String {
    let s = |h: &str| Server {
        host: h.into(),
        port: 993,
        security: Security::Tls,
    };
    db.run(|c| {
        account::create(
            c,
            NewAccount {
                name: name.into(),
                email: email.into(),
                username: email.into(),
                imap: s("imap.example.org"),
                smtp: s("smtp.example.org"),
            },
        )
    })
    .unwrap()
    .id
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
    let account = konto(&db, "Alice", "alice@example.org");
    Env {
        _tmp: tmp,
        db,
        vault,
        account,
    }
}

impl Env {
    fn import(
        &self,
        data: &[u8],
        pw: Option<&str>,
        acc: Option<&str>,
    ) -> mailkern::Result<Vec<keystore::ImportResult>> {
        self.db.run(|c| keystore::import(c, data, pw, acc))
    }

    fn info(&self, name: &str) -> keys::KeyInfo {
        self.import(&fixture(name), None, None).unwrap()[0]
            .info
            .clone()
            .unwrap()
    }
}

#[test]
fn gueltiger_gnupg_schluessel() {
    let e = env();
    let r = e.import(&fixture("gpg-kontakt.asc"), None, None).unwrap();
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].action, ImportAction::Added);
    let info = r[0].info.as_ref().unwrap();
    assert_eq!(info.status, Status::Valid, "{:?}", info.problems);
    assert!(info.can_encrypt && info.can_sign);
    assert_eq!(info.emails, vec!["kontakt@example.org"]);
    assert_eq!(info.fingerprint.len(), 40);
    let (_, k) =
        e.db.run(|c| keystore::encryption_key(c, "Kontakt@Example.org", now()))
            .unwrap()
            .unwrap();
    assert_eq!(k.fingerprint, info.fingerprint);
}

#[test]
fn rsa_3072_ist_gueltig() {
    let info = env().info("rsa3072.asc");
    assert_eq!(info.status, Status::Valid, "{:?}", info.problems);
    assert_eq!(info.algorithm, "RSA 3072");
    assert!(info.can_encrypt);
}

#[test]
fn widerrufener_schluessel_nicht_nutzbar() {
    let e = env();
    let info = e.info("widerrufen.asc");
    assert_eq!(info.status, Status::Revoked);
    assert!(!info.can_encrypt && !info.can_sign);
    assert!(
        e.db.run(|c| keystore::encryption_key(c, "widerrufen@example.org", now()))
            .unwrap()
            .is_none()
    );
}

#[test]
fn abgelaufener_schluessel_nicht_nutzbar() {
    let e = env();
    let info = e.info("abgelaufen.asc");
    assert_eq!(info.status, Status::Expired);
    assert!(info.expires.is_some());
    assert!(!info.can_encrypt);
    assert!(
        e.db.run(|c| keystore::encryption_key(c, "abgelaufen@example.org", now()))
            .unwrap()
            .is_none()
    );
}

#[test]
fn rsa_1024_ist_zu_schwach() {
    let info = env().info("rsa1024.asc");
    assert_eq!(info.status, Status::Weak);
    assert_eq!(info.algorithm, "RSA 1024");
    assert!(!info.can_encrypt);
    assert!(info.problems.iter().any(|p| p.contains("1024")));
}

#[test]
fn sha1_selbstsignatur_nicht_nutzbar() {
    let info = env().info("sha1.asc");
    assert_eq!(info.status, Status::Weak, "{:?}", info.problems);
    assert!(!info.can_encrypt && !info.can_sign);
}

#[test]
fn ohne_verschluesselungsschluessel() {
    let info = env().info("nur-signieren.asc");
    assert_eq!(info.status, Status::Valid);
    assert!(!info.can_encrypt);
    assert!(info.can_sign);
}

#[test]
fn erneuter_import_hebt_widerruf_nicht_auf() {
    let e = env();
    e.import(&fixture("widerrufen.asc"), None, None).unwrap();
    // Kopie ohne Widerrufssignatur (z. B. ältere Fassung vom Schlüsselserver).
    let k = Cert::from_bytes(&fixture("widerrufen.asc")).unwrap();
    let ohne =
        Cert::from_packets(k.into_packets().filter(
            |p| !matches!(p, Packet::Signature(s) if s.typ() == SignatureType::KeyRevocation),
        ))
        .unwrap();
    assert_eq!(
        keys::evaluate(&ohne, now()).status,
        Status::Valid,
        "Kopie ohne Widerruf wäre für sich gültig"
    );
    let r = e
        .import(&ohne.armored().to_vec().unwrap(), None, None)
        .unwrap();
    assert_eq!(r[0].info.as_ref().unwrap().status, Status::Revoked);
    let liste = e.db.run(|c| keystore::list(c)).unwrap();
    assert_eq!(liste[0].info.status, Status::Revoked);
}

#[test]
fn privater_schluessel_braucht_konto() {
    let e = env();
    let k = neuer_schluessel("Alice <alice@example.org>", None);
    let r = e.import(&armored_secret(&k), None, None).unwrap();
    assert_eq!(r[0].action, ImportAction::Rejected);
    assert!(e.db.run(|c| keystore::list(c)).unwrap().is_empty());
    let r = e
        .import(&armored_secret(&k), None, Some(&e.account))
        .unwrap();
    assert_eq!(r[0].action, ImportAction::Added);
    assert!(r[0].secret);
    let (sk, _) =
        e.db.run(|c| keystore::signing_key(c, &e.account, now()))
            .unwrap()
            .unwrap();
    assert_eq!(sk.fingerprint(), k.fingerprint());
    assert!(sk.is_tsk());
}

#[test]
fn passphrase_wird_geprueft_und_entfernt() {
    let e = env();
    let pw = testserver::random_secret();
    let k = neuer_schluessel("Alice <alice@example.org>", Some(&pw));
    let data = armored_secret(&k);
    assert!(matches!(
        e.import(&data, None, Some(&e.account)),
        Err(Error::PassphraseRequired)
    ));
    assert!(matches!(
        e.import(&data, Some("falsch-falsch"), Some(&e.account)),
        Err(Error::WrongPassphrase)
    ));
    assert!(
        e.db.run(|c| keystore::list(c)).unwrap().is_empty(),
        "nichts halb importiert"
    );
    let r = e.import(&data, Some(&pw), Some(&e.account)).unwrap();
    assert_eq!(r[0].action, ImportAction::Added);
    // Gespeicherter Schlüssel ist ohne Passphrase nutzbar.
    let (sk, _) =
        e.db.run(|c| keystore::signing_key(c, &e.account, now()))
            .unwrap()
            .unwrap();
    assert!(sk.keys().secret().all(|k| k.key().has_unencrypted_secret()));
}

#[test]
fn oeffentliche_kopie_ersetzt_privaten_schluessel_nicht() {
    let e = env();
    let k = neuer_schluessel("Alice <alice@example.org>", None);
    e.import(&armored_secret(&k), None, Some(&e.account))
        .unwrap();
    let r = e
        .import(&k.armored().to_vec().unwrap(), None, None)
        .unwrap();
    assert_eq!(r[0].action, ImportAction::Unchanged);
    assert!(
        e.db.run(|c| keystore::signing_key(c, &e.account, now()))
            .unwrap()
            .is_some()
    );
}

#[test]
fn kontotrennung_privater_schluessel() {
    let e = env();
    let b = konto(&e.db, "B", "b@example.org");
    let k = neuer_schluessel("Alice <alice@example.org>", None);
    e.import(&armored_secret(&k), None, Some(&e.account))
        .unwrap();
    assert!(
        e.db.run(|c| keystore::signing_key(c, &b, now()))
            .unwrap()
            .is_none()
    );
    assert!(
        e.db.run(|c| keystore::secret_keys(c, &b))
            .unwrap()
            .is_empty()
    );
    // Derselbe private Schlüssel lässt sich nicht einem zweiten Konto zuordnen.
    let r = e.import(&armored_secret(&k), None, Some(&b)).unwrap();
    assert_eq!(r[0].action, ImportAction::Rejected);
}

#[test]
fn oeffentliche_schluessel_ohne_private_teile() {
    let e = env();
    let k = neuer_schluessel("Alice <alice@example.org>", None);
    e.import(&armored_secret(&k), None, Some(&e.account))
        .unwrap();
    for c in e.db.run(|c| keystore::public_keys(c)).unwrap() {
        assert!(!c.is_tsk());
    }
    let (c, _) =
        e.db.run(|c| keystore::encryption_key(c, "alice@example.org", now()))
            .unwrap()
            .unwrap();
    assert!(!c.is_tsk());
}

#[test]
fn ungueltige_eingaben() {
    let e = env();
    assert!(e.import(b"", None, None).is_err());
    assert!(e.import(b"kein Schluessel", None, None).is_err());
    assert!(
        e.import(&vec![0x99; keystore::MAX_IMPORT + 1], None, None)
            .is_err()
    );
    assert!(
        e.import(&fixture("gpg-kontakt.asc"), None, Some("unbekannt"))
            .is_err()
    );
}

#[test]
fn manipulierte_selbstsignatur() {
    let e = env();
    let mut bin = Cert::from_bytes(&fixture("gpg-kontakt.asc"))
        .unwrap()
        .to_vec()
        .unwrap();
    // Letztes Byte (in der letzten Signatur) verändern.
    let n = bin.len() - 3;
    bin[n] ^= 0x55;
    match e.import(&bin, None, None) {
        Err(_) => {}
        Ok(r) => {
            for x in r {
                if let Some(i) = x.info {
                    // Die manipulierte Bindung darf nichts freischalten, was
                    // der Schlüssel ohne sie nicht könnte.
                    assert!(i.status != Status::Valid || !i.can_encrypt || i.problems.is_empty());
                }
            }
        }
    }
}

#[test]
fn private_schluessel_nicht_im_klartext() {
    let e = env();
    let k = neuer_schluessel("Alice <alice@example.org>", None);
    let bin = k.as_tsk().to_vec().unwrap();
    e.import(&armored_secret(&k), None, Some(&e.account))
        .unwrap();
    e.vault.lock();
    let probe = &bin[bin.len() - 40..];
    for f in std::fs::read_dir(e.vault.dir()).unwrap() {
        let inhalt = std::fs::read(f.unwrap().path()).unwrap();
        assert!(!inhalt.windows(probe.len()).any(|w| w == probe));
        assert!(!inhalt.windows(16).any(|w| w == b"alice@example.or"));
    }
}
