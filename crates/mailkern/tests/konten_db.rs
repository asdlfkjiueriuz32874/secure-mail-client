//! Konten im Tresor: Ablage, Löschen, keine Klartextspuren.

use std::fs;

use mailkern::account::{self, NewAccount, Security, Server};
use tresor::{KdfParams, Vault};

const KANARIE: &str = "kanarie-konto-7d1e@example.org";

fn neu() -> NewAccount {
    let s = |h: &str, p| Server {
        host: h.into(),
        port: p,
        security: Security::Tls,
    };
    NewAccount {
        name: "Synthetisches Konto".into(),
        email: KANARIE.into(),
        username: KANARIE.into(),
        imap: s("imap.example.org", 993),
        smtp: s("smtp.example.org", 465),
    }
}

fn passwort() -> String {
    testserver::random_secret()
}

#[test]
fn konto_anlegen_lesen_loeschen() {
    let tmp = tempfile::tempdir().unwrap();
    let v = Vault::create(&tmp.path().join("t"), &passwort(), KdfParams::RECOMMENDED).unwrap();
    let a = v
        .with_conn(|c, _| Ok(account::create(c, neu())))
        .unwrap()
        .unwrap();
    assert_eq!(a.id.len(), 32);
    let liste = v.with_conn(|c, _| Ok(account::list(c))).unwrap().unwrap();
    assert_eq!(liste, vec![a.clone()]);
    v.with_conn(|c, _| Ok(account::delete(c, &a.id)))
        .unwrap()
        .unwrap();
    assert!(matches!(
        v.with_conn(|c, _| Ok(account::get(c, &a.id))).unwrap(),
        Err(mailkern::Error::AccountNotFound)
    ));
}

#[test]
fn ungueltiges_konto_wird_nicht_gespeichert() {
    let tmp = tempfile::tempdir().unwrap();
    let v = Vault::create(&tmp.path().join("t"), &passwort(), KdfParams::RECOMMENDED).unwrap();
    let mut n = neu();
    n.imap.host = "boese host".into();
    assert!(
        v.with_conn(|c, _| Ok(account::create(c, n)))
            .unwrap()
            .is_err()
    );
    assert!(
        v.with_conn(|c, _| Ok(account::list(c)))
            .unwrap()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn datenbank_erzwingt_verschluesselte_verbindungsart() {
    // Auch an der Prüfung vorbei geschriebene Werte lehnt das Schema ab.
    let tmp = tempfile::tempdir().unwrap();
    let v = Vault::create(&tmp.path().join("t"), &passwort(), KdfParams::RECOMMENDED).unwrap();
    let r = v.with_conn(|c, _| {
        Ok(c.execute(
            "INSERT INTO accounts (id, name, email, username, imap_host, imap_port, imap_security,
                                   smtp_host, smtp_port, smtp_security)
             VALUES ('x', 'n', 'e', 'u', 'h', 143, 'plain', 'h', 25, 'plain')",
            [],
        ))
    });
    assert!(r.unwrap().is_err());
}

#[test]
fn kontodaten_nicht_im_klartext() {
    let tmp = tempfile::tempdir().unwrap();
    let v = Vault::create(&tmp.path().join("t"), &passwort(), KdfParams::RECOMMENDED).unwrap();
    v.with_conn(|c, _| Ok(account::create(c, neu())))
        .unwrap()
        .unwrap();
    v.lock();
    for e in fs::read_dir(tmp.path().join("t")).unwrap() {
        let inhalt = fs::read(e.unwrap().path()).unwrap();
        assert!(
            !inhalt
                .windows(KANARIE.len())
                .any(|w| w == KANARIE.as_bytes())
        );
        assert!(!inhalt.windows(16).any(|w| w == b"imap.example.org"));
    }
}
