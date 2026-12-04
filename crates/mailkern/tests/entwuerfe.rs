//! Entwürfe im Tresor: Ablage, Kontotrennung, Grenzen, Schutzpflicht bei
//! Antworten, Übergabe an den Postausgang, keine Klartextspuren.

use std::sync::Arc;

use mailkern::Error;
use mailkern::account::{self, Account, NewAccount, Security, Server};
use mailkern::drafts::{self, DraftData, ReplyMeta};
use mailkern::send::{self, Draft};
use mailkern::store::{Db, VaultDb};
use tresor::{KdfParams, Vault};

const KANARIE: &str = "KANARIE-entwurf-31d9";

struct Env {
    _tmp: tempfile::TempDir,
    vault: Arc<Vault>,
    db: VaultDb,
    a: Account,
    b: Account,
}

fn konto(db: &VaultDb, email: &str) -> Account {
    let s = |h: &str| Server {
        host: h.into(),
        port: 993,
        security: Security::Tls,
    };
    db.run(|c| {
        account::create(
            c,
            NewAccount {
                name: "Test".into(),
                email: email.into(),
                username: email.into(),
                imap: s("imap.example.org"),
                smtp: s("smtp.example.org"),
            },
        )
    })
    .unwrap()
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
    let a = konto(&db, "alice@example.org");
    let b = konto(&db, "bob@example.org");
    Env {
        _tmp: tmp,
        vault,
        db,
        a,
        b,
    }
}

fn inhalt() -> DraftData {
    DraftData {
        to: "bob@example.org, ".into(),
        cc: String::new(),
        bcc: String::new(),
        subject: "Halbfertig".into(),
        body: format!("Erste Zeile\n{KANARIE}"),
        encrypt: true,
        sign: true,
        html: None,
    }
}

fn enthaelt(hay: &[u8], s: &str) -> bool {
    hay.windows(s.len()).any(|w| w == s.as_bytes())
}

#[test]
fn speichern_laden_aendern_loeschen() {
    let e = env();
    let id =
        e.db.run(|c| drafts::insert(c, &e.a.id, &inhalt(), &ReplyMeta::default()))
            .unwrap();
    let d = e.db.run(|c| drafts::get(c, &e.a.id, id)).unwrap();
    assert_eq!(d.data, inhalt());
    assert!(!d.meta.protected);

    let mut neu = inhalt();
    neu.subject = "Fertig".into();
    neu.encrypt = false;
    e.db.run(|c| drafts::update(c, &e.a.id, id, &neu)).unwrap();
    let liste = e.db.run(|c| drafts::list(c, &e.a.id)).unwrap();
    assert_eq!(liste.len(), 1);
    assert_eq!(liste[0].subject, "Fertig");
    assert!(
        !e.db
            .run(|c| drafts::get(c, &e.a.id, id))
            .unwrap()
            .data
            .encrypt
    );

    e.db.run(|c| drafts::delete(c, &e.a.id, id)).unwrap();
    assert!(e.db.run(|c| drafts::list(c, &e.a.id)).unwrap().is_empty());
    assert!(matches!(
        e.db.run(|c| drafts::delete(c, &e.a.id, id)),
        Err(Error::NotFound)
    ));
}

#[test]
fn kontotrennung() {
    let e = env();
    let id =
        e.db.run(|c| drafts::insert(c, &e.a.id, &inhalt(), &ReplyMeta::default()))
            .unwrap();
    assert!(e.db.run(|c| drafts::list(c, &e.b.id)).unwrap().is_empty());
    assert!(matches!(
        e.db.run(|c| drafts::get(c, &e.b.id, id)),
        Err(Error::NotFound)
    ));
    assert!(matches!(
        e.db.run(|c| drafts::update(c, &e.b.id, id, &inhalt())),
        Err(Error::NotFound)
    ));
    assert!(matches!(
        e.db.run(|c| drafts::delete(c, &e.b.id, id)),
        Err(Error::NotFound)
    ));
    // Entwurf von A ist unverändert da.
    assert_eq!(e.db.run(|c| drafts::list(c, &e.a.id)).unwrap().len(), 1);
}

#[test]
fn grenzen() {
    let e = env();
    let mut d = inhalt();
    d.body = "x".repeat(send::MAX_BODY + 1);
    assert!(matches!(
        e.db.run(|c| drafts::insert(c, &e.a.id, &d, &ReplyMeta::default())),
        Err(Error::InvalidInput(_))
    ));
    let mut d = inhalt();
    d.subject = "x".repeat(send::MAX_SUBJECT_CHARS + 1);
    assert!(
        e.db.run(|c| drafts::insert(c, &e.a.id, &d, &ReplyMeta::default()))
            .is_err()
    );
    let mut d = inhalt();
    d.bcc = "a".repeat(drafts::MAX_ADDRESS_FIELD + 1);
    assert!(
        e.db.run(|c| drafts::insert(c, &e.a.id, &d, &ReplyMeta::default()))
            .is_err()
    );
}

#[test]
fn schutzpflicht_bleibt_beim_aendern() {
    let e = env();
    let meta = ReplyMeta {
        reply_to: Some(7),
        protected: true,
        in_reply_to: Some("<1@example.org>".into()),
        references: vec!["<0@example.org>".into(), "<1@example.org>".into()],
        ..Default::default()
    };
    let id =
        e.db.run(|c| drafts::insert(c, &e.a.id, &inhalt(), &meta))
            .unwrap();
    let mut d = inhalt();
    d.encrypt = false;
    e.db.run(|c| drafts::update(c, &e.a.id, id, &d)).unwrap();
    let gespeichert = e.db.run(|c| drafts::get(c, &e.a.id, id)).unwrap();
    assert_eq!(
        gespeichert.meta, meta,
        "Bezug und Schutzpflicht unverändert"
    );
    // Senden ohne Verschlüsselung scheitert im Kern.
    let r = send::compose(
        &e.a,
        Draft {
            to: vec!["bob@example.org".into()],
            body: d.body,
            in_reply_to: gespeichert.meta.in_reply_to.clone(),
            references: gespeichert.meta.references.clone(),
            ..Default::default()
        },
        send::Protection::default(),
        gespeichert.meta.protected,
        &send::KeySet::default(),
    );
    assert!(matches!(r, Err(Error::ProtectedReply)));
}

#[test]
fn antwortbezug_aus_verschluesselter_nachricht() {
    let raw = b"From: bob@example.org\r\nTo: alice@example.org\r\nSubject: [...]\r\nMessage-ID: <9@example.org>\r\nMIME-Version: 1.0\r\nContent-Type: multipart/encrypted; protocol=\"application/pgp-encrypted\"; boundary=\"b\"\r\n\r\n--b\r\nContent-Type: application/pgp-encrypted\r\n\r\nVersion: 1\r\n--b\r\nContent-Type: application/octet-stream\r\n\r\n-----BEGIN PGP MESSAGE-----\r\n-----END PGP MESSAGE-----\r\n--b--\r\n";
    let m = drafts::reply_meta(5, raw).unwrap();
    assert!(m.protected);
    assert_eq!(m.reply_to, Some(5));
    assert_eq!(m.in_reply_to.as_deref(), Some("<9@example.org>"));
    let klar =
        b"From: bob@example.org\r\nSubject: Hallo\r\nMessage-ID: <8@example.org>\r\n\r\nText\r\n";
    assert!(!drafts::reply_meta(5, klar).unwrap().protected);
}

#[test]
fn senden_uebernimmt_entwurf_atomar() {
    let e = env();
    let id =
        e.db.run(|c| drafts::insert(c, &e.a.id, &inhalt(), &ReplyMeta::default()))
            .unwrap();
    let out = send::build(
        &e.a,
        Draft {
            to: vec!["bob@example.org".into()],
            body: "x".into(),
            ..Default::default()
        },
    )
    .unwrap();

    // Fremder Entwurf: alles wird zurückgenommen, nichts im Postausgang.
    let r =
        e.db.run(|c| send::enqueue_draft(c, &e.b.id, std::slice::from_ref(&out), Some(id)));
    assert!(matches!(r, Err(Error::NotFound)));
    assert!(e.db.run(|c| send::list(c, &e.b.id)).unwrap().is_empty());
    assert_eq!(e.db.run(|c| drafts::list(c, &e.a.id)).unwrap().len(), 1);

    // Eigener Entwurf: im Postausgang, Entwurf weg.
    e.db.run(|c| send::enqueue_draft(c, &e.a.id, std::slice::from_ref(&out), Some(id)))
        .unwrap();
    assert_eq!(e.db.run(|c| send::list(c, &e.a.id)).unwrap().len(), 1);
    assert!(e.db.run(|c| drafts::list(c, &e.a.id)).unwrap().is_empty());
}

#[test]
fn konto_loeschen_entfernt_entwuerfe() {
    let e = env();
    e.db.run(|c| drafts::insert(c, &e.a.id, &inhalt(), &ReplyMeta::default()))
        .unwrap();
    e.db.run(|c| account::delete(c, &e.a.id)).unwrap();
    let n: i64 =
        e.db.run(|c| Ok(c.query_row("SELECT count(*) FROM drafts", [], |r| r.get(0))?))
            .unwrap();
    assert_eq!(n, 0);
}

#[test]
fn gesperrt_kein_zugriff_und_kein_klartext_auf_der_platte() {
    let e = env();
    e.db.run(|c| drafts::insert(c, &e.a.id, &inhalt(), &ReplyMeta::default()))
        .unwrap();
    e.vault.lock();
    assert!(e.db.run(|c| drafts::list(c, &e.a.id)).is_err());
    assert!(
        e.db.run(|c| drafts::insert(c, &e.a.id, &inhalt(), &ReplyMeta::default()))
            .is_err()
    );
    for f in std::fs::read_dir(e.vault.dir()).unwrap() {
        let inhalt = std::fs::read(f.unwrap().path()).unwrap();
        assert!(!enthaelt(&inhalt, KANARIE));
        assert!(!enthaelt(&inhalt, "Halbfertig"));
    }
}
