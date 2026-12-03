//! Konten bearbeiten und löschen: Änderungserkennung, verworfene Daten bei
//! neuem Postfach, Zugangsdaten nie an ein anderes Ziel, Löschumfang.

use std::sync::Arc;

use mailkern::Error;
use mailkern::account::{self, Account, NewAccount, Security, Server};
use mailkern::credentials::{self, CredentialKey, CredentialStore, Service, SessionStore};
use mailkern::drafts::{self, DraftData, ReplyMeta};
use mailkern::store::{self, Db, NewMessage, RemoteFolder, SpecialUse, VaultDb};
use tresor::{KdfParams, Vault};

struct Env {
    _tmp: tempfile::TempDir,
    db: VaultDb,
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
    Env {
        db: VaultDb::new(vault).unwrap(),
        _tmp: tmp,
    }
}

fn eingabe(email: &str, imap: &str) -> NewAccount {
    NewAccount {
        name: "Alice".into(),
        email: email.into(),
        username: email.into(),
        imap: Server {
            host: imap.into(),
            port: 993,
            security: Security::Tls,
        },
        smtp: Server {
            host: "smtp.example.org".into(),
            port: 465,
            security: Security::Tls,
        },
    }
}

fn als_eingabe(a: &Account) -> NewAccount {
    NewAccount {
        name: a.name.clone(),
        email: a.email.clone(),
        username: a.username.clone(),
        imap: a.imap.clone(),
        smtp: a.smtp.clone(),
    }
}

impl Env {
    fn konto(&self, email: &str) -> Account {
        self.db
            .run(|c| account::create(c, eingabe(email, "imap.example.org")))
            .unwrap()
    }

    fn post_ablegen(&self, acc: &str) {
        self.db
            .run(|c| {
                store::sync_folders(
                    c,
                    acc,
                    &[RemoteFolder {
                        name: "INBOX".into(),
                        delimiter: None,
                        special_use: Some(SpecialUse::Inbox),
                        selectable: true,
                    }],
                )
            })
            .unwrap();
        let f = self.db.run(|c| store::local_folders(c, acc)).unwrap()[0].id;
        self.db
            .run(|c| store::set_uidvalidity(c, acc, f, 1))
            .unwrap();
        self.db
            .run(|c| {
                store::insert_messages(
                    c,
                    acc,
                    f,
                    1,
                    vec![NewMessage {
                        uid: 1,
                        flags: String::new(),
                        size: 10,
                        internal_date: None,
                        raw: Some(b"Subject: x\r\n\r\ny".to_vec()),
                        header: None,
                    }],
                )
            })
            .unwrap();
        self.db
            .run(|c| {
                drafts::insert(
                    c,
                    acc,
                    &DraftData {
                        body: "Entwurf".into(),
                        ..Default::default()
                    },
                    &ReplyMeta::default(),
                )
            })
            .unwrap();
    }

    fn zahl(&self, sql: &str, acc: &str) -> i64 {
        self.db
            .run(|c| Ok(c.query_row(sql, [acc], |r| r.get(0))?))
            .unwrap()
    }
}

#[test]
fn name_aendern_ohne_verbindungsaenderung() {
    let e = env();
    let a = e.konto("alice@example.org");
    e.post_ablegen(&a.id);
    let mut n = als_eingabe(&a);
    n.name = "Alice privat".into();
    n.email = "alice.privat@example.org".into();
    n.username = a.username.clone();
    let (neu, ch) = e.db.run(|c| account::update(c, &a.id, n)).unwrap();
    assert_eq!(neu.name, "Alice privat");
    assert_eq!(ch, account::Changes::default());
    assert_eq!(
        e.zahl("SELECT count(*) FROM messages WHERE account_id = ?1", &a.id),
        1
    );
}

#[test]
fn nur_verschluesselungsart_geaendert() {
    let e = env();
    let a = e.konto("alice@example.org");
    let mut n = als_eingabe(&a);
    n.smtp.security = Security::StartTls;
    let (_, ch) = e.db.run(|c| account::update(c, &a.id, n)).unwrap();
    assert!(ch.connection && !ch.imap_target && !ch.smtp_target);
}

#[test]
fn neues_postfach_verwirft_lokale_nachrichten() {
    let e = env();
    let a = e.konto("alice@example.org");
    let b = e.konto("bob@example.org");
    e.post_ablegen(&a.id);
    e.post_ablegen(&b.id);
    let mut n = als_eingabe(&a);
    n.imap.host = "IMAP.neu.example.org".into();
    let (_, ch) = e.db.run(|c| account::update(c, &a.id, n)).unwrap();
    assert!(ch.imap_target && ch.connection && !ch.smtp_target);
    assert_eq!(
        e.zahl("SELECT count(*) FROM folders WHERE account_id = ?1", &a.id),
        0
    );
    assert_eq!(
        e.zahl("SELECT count(*) FROM messages WHERE account_id = ?1", &a.id),
        0
    );
    // Entwürfe bleiben; anderes Konto unberührt.
    assert_eq!(
        e.zahl("SELECT count(*) FROM drafts WHERE account_id = ?1", &a.id),
        1
    );
    assert_eq!(
        e.zahl("SELECT count(*) FROM messages WHERE account_id = ?1", &b.id),
        1
    );
}

#[test]
fn groesse_der_hostnamen_zaehlt_nicht() {
    let e = env();
    let a = e.konto("alice@example.org");
    let mut n = als_eingabe(&a);
    n.imap.host = "IMAP.Example.ORG".into();
    let (_, ch) = e.db.run(|c| account::update(c, &a.id, n)).unwrap();
    assert!(!ch.imap_target);
}

#[test]
fn ungueltige_aenderungen_abgelehnt() {
    let e = env();
    let a = e.konto("alice@example.org");
    let mut n = als_eingabe(&a);
    n.imap.host = "imap example.org".into();
    assert!(e.db.run(|c| account::update(c, &a.id, n)).is_err());
    let mut n = als_eingabe(&a);
    n.smtp.port = 0;
    assert!(e.db.run(|c| account::update(c, &a.id, n)).is_err());
    assert!(matches!(
        e.db.run(|c| account::update(c, "unbekannt", als_eingabe(&a))),
        Err(Error::AccountNotFound)
    ));
    // Unverändert gespeichert.
    let gespeichert = e.db.run(|c| account::get(c, &a.id)).unwrap();
    assert_eq!(gespeichert.imap.host, "imap.example.org");
}

#[test]
fn zugangsdaten_nie_an_ein_anderes_ziel() {
    let store = SessionStore::default();
    let alt = Account {
        id: "a".into(),
        name: "A".into(),
        email: "alice@example.org".into(),
        username: "alice".into(),
        imap: Server {
            host: "imap.example.org".into(),
            port: 993,
            security: Security::Tls,
        },
        smtp: Server {
            host: "smtp.example.org".into(),
            port: 465,
            security: Security::Tls,
        },
    };
    let pw = testserver::random_secret();
    for svc in [Service::Imap, Service::Smtp] {
        store.store(&CredentialKey::new(&alt, svc), &pw).unwrap();
    }
    let mut neu = alt.clone();
    neu.imap.host = "imap.fremd.example.org".into();

    // Ohne neues Passwort: Fehler, nichts verschoben.
    assert!(matches!(
        credentials::rebind(&store, &alt, &neu, None),
        Err(Error::MissingCredentials)
    ));
    assert!(
        store
            .load(&CredentialKey::new(&neu, Service::Imap))
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .load(&CredentialKey::new(&alt, Service::Imap))
            .unwrap()
            .is_some()
    );

    // Mit neuem Passwort: unter dem neuen Ziel, altes entfernt.
    let pw2 = testserver::random_secret();
    credentials::rebind(&store, &alt, &neu, Some(&pw2)).unwrap();
    assert_eq!(
        store
            .load(&CredentialKey::new(&neu, Service::Imap))
            .unwrap()
            .as_deref()
            .map(|s| s.as_str()),
        Some(pw2.as_str())
    );
    assert!(
        store
            .load(&CredentialKey::new(&alt, Service::Imap))
            .unwrap()
            .is_none()
    );

    // Gleiches Ziel ohne Passwort: bleibt.
    let mut umbenannt = neu.clone();
    umbenannt.name = "B".into();
    credentials::rebind(&store, &neu, &umbenannt, None).unwrap();
    assert!(
        store
            .load(&CredentialKey::new(&umbenannt, Service::Smtp))
            .unwrap()
            .is_some()
    );
}

#[test]
fn loeschen_zeigt_umfang_und_entfernt_alles_des_kontos() {
    let e = env();
    let a = e.konto("alice@example.org");
    let b = e.konto("bob@example.org");
    e.post_ablegen(&a.id);
    e.post_ablegen(&b.id);
    let k = sequoia_openpgp::cert::CertBuilder::general_purpose(Some("Alice <alice@example.org>"))
        .generate()
        .unwrap()
        .0;
    use sequoia_openpgp::serialize::SerializeInto;
    e.db.run(|c| {
        mailkern::openpgp::keystore::import(
            c,
            &k.as_tsk().armored().to_vec().unwrap(),
            None,
            Some(&a.id),
        )
    })
    .unwrap();
    let s = e.db.run(|c| account::deletion_summary(c, &a.id)).unwrap();
    assert_eq!(
        s,
        account::DeletionSummary {
            messages: 1,
            drafts: 1,
            outbox_unsent: 0,
            secret_keys: 1,
        }
    );
    e.db.run(|c| account::delete(c, &a.id)).unwrap();
    for t in ["folders", "messages", "drafts", "outbox", "pgp_keys"] {
        assert_eq!(
            e.zahl(
                &format!("SELECT count(*) FROM {t} WHERE account_id = ?1"),
                &a.id
            ),
            0,
            "{t}"
        );
    }
    assert_eq!(
        e.zahl("SELECT count(*) FROM messages WHERE account_id = ?1", &b.id),
        1
    );
    assert!(matches!(
        e.db.run(|c| account::deletion_summary(c, &a.id)),
        Err(Error::AccountNotFound)
    ));
}
