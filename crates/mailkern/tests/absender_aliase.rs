//! Absender wählen und Aliase je Konto (#152, Feature 41/42). Nur
//! synthetische Daten; Passwörter zur Laufzeit erzeugt.

use std::sync::Arc;

use mailkern::account::{self, Account, NewAccount, Security, Server};
use mailkern::aliases::{self, LastSender};
use mailkern::drafts::{self, DraftData, ReplyMeta};
use mailkern::send::{self, Draft, Status};
use mailkern::store::{Db, VaultDb};
use mailkern::tls::Trust;
use testserver::smtp::{self as fake_smtp, Misbehavior, SmtpServer};
use testserver::{HOST, TestCa, random_secret};
use tresor::{KdfParams, Vault};

fn neu(name: &str, email: &str, smtp_port: u16) -> NewAccount {
    let s = |port| Server {
        host: HOST.into(),
        port,
        security: Security::Tls,
    };
    NewAccount {
        name: name.into(),
        email: email.into(),
        username: email.into(),
        imap: s(993),
        smtp: s(smtp_port),
    }
}

fn db() -> (tempfile::TempDir, VaultDb) {
    let tmp = tempfile::tempdir().unwrap();
    let vault = Arc::new(
        Vault::create(
            &tmp.path().join("t"),
            &random_secret(),
            KdfParams::RECOMMENDED,
        )
        .unwrap(),
    );
    let db = VaultDb::new(vault).unwrap();
    (tmp, db)
}

fn create(db: &VaultDb, name: &str, email: &str) -> Account {
    db.run(|c| account::create(c, neu(name, email, 465)))
        .unwrap()
}

#[test]
fn aliase_anlegen_aendern_loeschen() {
    let (_t, db) = db();
    let a = create(&db, "Alice", "alice@example.org");
    let al = db
        .run(|c| aliases::save(c, &a.id, None, " info@example.org ", Some(" Info ")))
        .unwrap();
    assert_eq!(al.email, "info@example.org");
    assert_eq!(al.name.as_deref(), Some("Info"));
    assert!(!al.managed);
    // Leerer Name gilt als „kein Name“.
    let al2 = db
        .run(|c| aliases::save(c, &a.id, None, "support@example.org", Some("  ")))
        .unwrap();
    assert_eq!(al2.name, None);
    // Ändern.
    let al = db
        .run(|c| aliases::save(c, &a.id, Some(al.id), "kontakt@example.org", None))
        .unwrap();
    assert_eq!(al.email, "kontakt@example.org");
    let list = db.run(|c| aliases::list(c, &a.id)).unwrap();
    assert_eq!(
        list.iter().map(|x| x.email.as_str()).collect::<Vec<_>>(),
        ["kontakt@example.org", "support@example.org"]
    );
    db.run(|c| aliases::delete(c, &a.id, al.id)).unwrap();
    assert_eq!(db.run(|c| aliases::list(c, &a.id)).unwrap().len(), 1);
    // Konto gelöscht: Aliase gehen mit.
    db.run(|c| account::delete(c, &a.id)).unwrap();
    assert!(db.run(|c| aliases::list(c, &a.id)).unwrap().is_empty());
}

#[test]
fn aliase_ungueltig_abgelehnt() {
    let (_t, db) = db();
    let a = create(&db, "Alice", "alice@example.org");
    let b = create(&db, "Bert", "bert@example.org");
    let save = |acc: &str, email: &str, name: Option<&str>| {
        db.run(|c| aliases::save(c, acc, None, email, name))
    };
    save(&a.id, "info@example.org", None).unwrap();
    for (email, name) in [
        ("", None),
        ("kaputt", None),
        ("a b@example.org", None),
        ("x@example.org\r\nBcc: y@example.org", None),
        ("alice@example.org", None),       // Kontoadresse
        ("ALICE@example.org", None),       // Kontoadresse, andere Schreibweise
        ("info@example.org", None),        // doppelt
        ("INFO@EXAMPLE.ORG", None),        // doppelt, andere Schreibweise
        ("neu@example.org", Some("a\nb")), // Steuerzeichen
        ("neu@example.org", Some("<x@example.org>")),
    ] {
        assert!(save(&a.id, email, name).is_err(), "{email:?} {name:?}");
    }
    let lang = "x".repeat(101);
    assert!(save(&a.id, "neu@example.org", Some(&lang)).is_err());
    // Unbekanntes Konto.
    assert!(save("gibt-es-nicht", "neu@example.org", None).is_err());
    // Alias eines anderen Kontos weder ändern noch löschen.
    let al = db.run(|c| aliases::list(c, &a.id)).unwrap()[0].clone();
    assert!(
        db.run(|c| aliases::save(c, &b.id, Some(al.id), "neu@example.org", None))
            .is_err()
    );
    assert!(db.run(|c| aliases::delete(c, &b.id, al.id)).is_err());
    assert_eq!(db.run(|c| aliases::list(c, &a.id)).unwrap(), vec![al]);
    // Höchstens 20.
    for i in 1..20 {
        save(&a.id, &format!("a{i}@example.org"), None).unwrap();
    }
    assert!(save(&a.id, "a20@example.org", None).is_err());
    // Dieselbe Adresse darf ein anderes Konto als Alias führen.
    save(&b.id, "info@example.org", None).unwrap();
}

#[test]
fn verwaltete_aliase() {
    let (_t, db) = db();
    let a = create(&db, "Alice", "alice@example.org");
    db.run(|c| aliases::save(c, &a.id, None, "eigen@example.org", None))
        .unwrap();
    let items = vec![
        ("info@example.org".to_owned(), Some("Info".to_owned())),
        ("EIGEN@example.org".to_owned(), None),
        // Kontoadresse und Doppelte werden übersprungen.
        ("alice@example.org".to_owned(), None),
        ("Info@example.org".to_owned(), None),
    ];
    db.run(|c| aliases::replace_managed(c, &a.id, &items))
        .unwrap();
    let list = db.run(|c| aliases::list(c, &a.id)).unwrap();
    assert_eq!(list.len(), 2);
    assert!(list.iter().all(|x| x.managed));
    // Verwaltete Aliase sind schreibgeschützt.
    let id = list[0].id;
    assert!(
        db.run(|c| aliases::save(c, &a.id, Some(id), "x@example.org", None))
            .is_err()
    );
    assert!(db.run(|c| aliases::delete(c, &a.id, id)).is_err());
    // Ungültiger Eintrag: nichts geändert (alles oder nichts).
    let bad = vec![
        ("neu@example.org".to_owned(), None),
        ("kaputt".to_owned(), None),
    ];
    assert!(
        db.run(|c| aliases::replace_managed(c, &a.id, &bad))
            .is_err()
    );
    assert_eq!(db.run(|c| aliases::list(c, &a.id)).unwrap(), list);
    // Neue Lieferung ersetzt die alte; fehlende fallen weg.
    db.run(|c| aliases::replace_managed(c, &a.id, &[("neu@example.org".into(), None)]))
        .unwrap();
    let list = db.run(|c| aliases::list(c, &a.id)).unwrap();
    assert_eq!(
        list.iter().map(|x| x.email.as_str()).collect::<Vec<_>>(),
        ["neu@example.org"]
    );
    // Konto nicht mehr verwaltet: wieder bearbeitbar.
    db.run(|c| aliases::release_managed(c, &a.id)).unwrap();
    db.run(|c| aliases::delete(c, &a.id, list[0].id)).unwrap();
}

#[test]
fn absenderliste_und_pruefung() {
    let (_t, db) = db();
    let b = create(&db, "Bert", "bert@example.org");
    let a = create(&db, "Alice", "alice@example.org");
    db.run(|c| aliases::save(c, &a.id, None, "info@example.org", Some("Info-Team")))
        .unwrap();
    db.run(|c| aliases::save(c, &a.id, None, "support@example.org", None))
        .unwrap();
    // Kontoreihenfolge (nach Name), je Konto Hauptadresse zuerst.
    let s = db.run(|c| aliases::senders(c)).unwrap();
    let v: Vec<(&str, &str, &str, bool)> = s
        .iter()
        .map(|x| {
            (
                x.account_name.as_str(),
                x.email.as_str(),
                x.name.as_str(),
                x.alias,
            )
        })
        .collect();
    assert_eq!(
        v,
        [
            ("Alice", "alice@example.org", "Alice", false),
            ("Alice", "info@example.org", "Info-Team", true),
            ("Alice", "support@example.org", "Alice", true),
            ("Bert", "bert@example.org", "Bert", false),
        ]
    );
    // Prüfung beim Senden: Hauptadresse und eigene Aliase ja.
    let (acc, alias) = db
        .run(|c| aliases::resolve(c, &a.id, "Alice@Example.org"))
        .unwrap();
    assert_eq!((acc.email.as_str(), alias), ("alice@example.org", false));
    let (acc, alias) = db
        .run(|c| aliases::resolve(c, &a.id, "INFO@example.org"))
        .unwrap();
    assert_eq!(
        (
            acc.id.as_str(),
            acc.name.as_str(),
            acc.email.as_str(),
            alias
        ),
        (a.id.as_str(), "Info-Team", "info@example.org", true)
    );
    // Missbrauch: fremde Adresse oder Adresse eines anderen Kontos nein.
    for (acc, email) in [
        (&a.id, "bert@example.org"),
        (&b.id, "info@example.org"),
        (&a.id, "chef@example.com"),
        (&a.id, ""),
        (&"gibt-es-nicht".to_owned(), "alice@example.org"),
    ] {
        assert!(
            db.run(|c| aliases::resolve(c, acc, email)).is_err(),
            "{email}"
        );
    }
    // Zuletzt genutzter Absender.
    assert_eq!(db.run(|c| aliases::last_sender(c)).unwrap(), None);
    let l = LastSender {
        account_id: a.id.clone(),
        email: "info@example.org".into(),
    };
    db.run(|c| aliases::set_last_sender(c, &l)).unwrap();
    assert_eq!(db.run(|c| aliases::last_sender(c)).unwrap(), Some(l));
}

/// Empfangen in Bert, gesendet über Alice mit Alias: From und Umschlag
/// tragen den Alias, der Entwurf in Bert wird entfernt, der Auftrag liegt
/// im Postausgang von Alice.
#[tokio::test]
async fn senden_ueber_anderes_konto_mit_alias() {
    let (_t, db) = db();
    let ca = TestCa::new("Test-CA Absender");
    let password = random_secret();
    let smtp = SmtpServer::start(fake_smtp::Config {
        mode: fake_smtp::Mode::ImplicitTls,
        tls: ca.server_config(&[HOST]),
        user: "alice@example.org".into(),
        password: password.clone(),
        misbehavior: Misbehavior::None,
    })
    .await;
    let alice = db
        .run(|c| account::create(c, neu("Alice", "alice@example.org", smtp.port())))
        .unwrap();
    let bert = create(&db, "Bert", "bert@example.org");
    db.run(|c| aliases::save(c, &alice.id, None, "info@example.org", Some("Info")))
        .unwrap();
    let draft = db
        .run(|c| {
            drafts::insert(
                c,
                &bert.id,
                &DraftData {
                    to: "carla@example.com".into(),
                    subject: "Antwort".into(),
                    body: "Hallo".into(),
                    ..Default::default()
                },
                &ReplyMeta::default(),
            )
        })
        .unwrap();

    let (sender, alias) = db
        .run(|c| aliases::resolve(c, &alice.id, "info@example.org"))
        .unwrap();
    assert!(alias);
    let out = send::build(
        &sender,
        Draft {
            to: vec!["carla@example.com".into()],
            subject: "Antwort".into(),
            body: "Hallo".into(),
            ..Default::default()
        },
    )
    .unwrap();
    // Falsches Heimatkonto für den Entwurf: nichts abgelegt.
    assert!(
        db.run(|c| send::enqueue_with_draft(
            c,
            &alice.id,
            std::slice::from_ref(&out),
            Some((&alice.id, draft)),
            None
        ))
        .is_err()
    );
    assert!(db.run(|c| send::list(c, &alice.id)).unwrap().is_empty());
    let ids = db
        .run(|c| {
            send::enqueue_with_draft(
                c,
                &alice.id,
                std::slice::from_ref(&out),
                Some((&bert.id, draft)),
                None,
            )
        })
        .unwrap();
    assert!(db.run(|c| drafts::list(c, &bert.id)).unwrap().is_empty());
    assert!(db.run(|c| send::list(c, &bert.id)).unwrap().is_empty());
    let st = send::deliver(
        &db,
        &alice,
        &password,
        &Trust::Roots(vec![ca.root()]),
        ids[0],
    )
    .await
    .unwrap();
    assert_eq!(st, Status::Accepted);
    let log = smtp.log();
    let m = &log.accepted[0];
    assert_eq!(m.from, "info@example.org");
    let data = String::from_utf8_lossy(&m.data);
    assert!(data.contains("From: Info <info@example.org>"), "{data}");
    assert!(!data.contains("alice@example.org"));
}

/// Relay-Config Version 3 mit Aliasen; Version 1 ohne.
#[test]
fn relay_config_aliase() {
    use mailkern::autoconfig::{Fetched, parse_any};
    let doc = |version: u32, aliases: &str| {
        let pw = random_secret();
        format!(
            r#"{{"version":{version},"accounts":[{{"id":"a-mail","name":"Alice","email":"alice@example.org","username":"alice","password":"{pw}","imap":{{"host":"imap.example.org","port":993,"security":"tls"}},"smtp":{{"host":"smtp.example.org","port":465,"security":"tls"}}{aliases}}}]}}"#
        )
    };
    let Fetched::Config(c) = parse_any(
        doc(
            3,
            r#","aliases":[{"email":"info@example.org","name":"Info"},{"email":"support@example.org"}]"#,
        )
        .as_bytes(),
    )
    .unwrap() else {
        panic!("keine Config")
    };
    assert_eq!(
        c.accounts[0].aliases,
        vec![
            ("info@example.org".to_owned(), Some("Info".to_owned())),
            ("support@example.org".to_owned(), None)
        ]
    );
    // Ohne Aliase; `null` gilt wie bei den Listen als nicht angegeben.
    for (v, a) in [(1, ""), (3, ""), (3, r#","aliases":null"#)] {
        let Fetched::Config(c) = parse_any(doc(v, a).as_bytes()).unwrap() else {
            panic!("keine Config")
        };
        assert!(c.accounts[0].aliases.is_empty());
    }
    let many: Vec<String> = (0..21)
        .map(|i| format!(r#"{{"email":"a{i}@example.org"}}"#))
        .collect();
    let many = format!(r#","aliases":[{}]"#, many.join(","));
    for (v, a) in [
        (1, r#","aliases":[{"email":"info@example.org"}]"#),
        (1, r#","aliases":[]"#),
        (3, r#","aliases":[{"email":"kaputt"}]"#),
        (3, r#","aliases":[{"email":"alice@example.org"}]"#),
        (
            3,
            r#","aliases":[{"email":"info@example.org"},{"email":"INFO@example.org"}]"#,
        ),
        (3, r#","aliases":[{"email":"info@example.org","x":1}]"#),
        (
            3,
            r#","aliases":[{"email":"info@example.org","name":"a\u0007b"}]"#,
        ),
        (3, many.as_str()),
        (4, ""),
    ] {
        assert!(parse_any(doc(v, a).as_bytes()).is_err(), "{v} {a}");
    }
}
