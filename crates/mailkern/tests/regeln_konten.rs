//! Regeln mit Konto als Bedingung (#143): ohne Konto-Bedingung für alle
//! Konten, Konto-Bedingung als Filter, Verschieben nur mit genau dem Konto
//! des Zielordners, alte Regeln mit `accountId`. Nur synthetische Daten.

use std::sync::Arc;

use mailkern::account::{self, NewAccount, Security, Server};
use mailkern::rules::{self, Action, Condition, Field, Match, Rule};
use mailkern::store::{self, Db, VaultDb};
use mailkern::tls::Trust;
use mailkern::{Error, imap, sync};
use testserver::imap::{Config, ImapServer, Misbehavior, Mode, Shared};
use testserver::{HOST, TestCa, random_secret};
use tresor::{KdfParams, Vault};

struct Acc {
    id: String,
    user: String,
    password: String,
    store: Shared,
    server: ImapServer,
}

struct Env {
    _tmp: tempfile::TempDir,
    vault: Arc<Vault>,
    ca: TestCa,
    a: Acc,
    b: Acc,
}

fn mail(from: &str, subject: &str) -> Vec<u8> {
    format!("From: {from}\r\nTo: x@example.org\r\nSubject: {subject}\r\nMessage-ID: <{subject}-{from}>\r\n\r\nText\r\n")
        .into_bytes()
}

async fn account(db: &VaultDb, ca: &TestCa, name: &str, junk: bool) -> Acc {
    let store: Shared = Default::default();
    {
        let mut st = store.lock().unwrap();
        if junk {
            st.create("Spam", &["\\Junk"]);
        }
        st.create("Ablage", &[]);
        st.add("INBOX", &mail("news@shop.example.org", "Newsletter"), &[]);
        st.add("INBOX", &mail("bob@example.org", "Projekt"), &[]);
    }
    let user = format!("{}@example.org", name.to_lowercase());
    let password = random_secret();
    let server = ImapServer::start(Config {
        mode: Mode::ImplicitTls,
        tls: ca.server_config(&[HOST]),
        user: user.clone(),
        password: password.clone(),
        misbehavior: Misbehavior::None,
        store: store.clone(),
    })
    .await;
    let s = |h: &str| Server {
        host: h.into(),
        port: 993,
        security: Security::Tls,
    };
    let id = db
        .run(|c| {
            account::create(
                c,
                NewAccount {
                    name: name.into(),
                    email: user.clone(),
                    username: user.clone(),
                    imap: s("imap.example.org"),
                    smtp: s("smtp.example.org"),
                },
            )
        })
        .unwrap()
        .id;
    Acc {
        id,
        user,
        password,
        store,
        server,
    }
}

async fn env() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let vault = Arc::new(
        Vault::create(
            &tmp.path().join("t"),
            &random_secret(),
            KdfParams::RECOMMENDED,
        )
        .unwrap(),
    );
    let ca = TestCa::new("Test-CA Regeln Konten");
    let db = VaultDb::new(vault.clone()).unwrap();
    let a = account(&db, &ca, "Alice", true).await;
    // Konto B ohne Spam-Ordner.
    let b = account(&db, &ca, "Bob", false).await;
    let e = Env {
        _tmp: tmp,
        vault,
        ca,
        a,
        b,
    };
    e.sync(&e.a).await;
    e.sync(&e.b).await;
    e
}

impl Env {
    fn db(&self) -> VaultDb {
        VaultDb::new(self.vault.clone()).unwrap()
    }
    async fn session(&self, acc: &Acc) -> imap::ImapSession {
        imap::connect(
            &Server {
                host: HOST.into(),
                port: acc.server.port(),
                security: Security::Tls,
            },
            &acc.user,
            &acc.password,
            &Trust::Roots(vec![self.ca.root()]),
        )
        .await
        .unwrap()
    }
    async fn sync(&self, acc: &Acc) {
        let mut s = self.session(acc).await;
        sync::sync_account(&mut s, &acc.id, &self.db())
            .await
            .unwrap();
        let _ = s.logout().await;
    }
    fn folder(&self, acc: &Acc, name: &str) -> i64 {
        self.db()
            .run(|c| store::local_folders(c, &acc.id))
            .unwrap()
            .into_iter()
            .find(|f| f.name == name)
            .unwrap()
            .id
    }
    async fn run_inbox(&self, acc: &Acc) -> rules::RunReport {
        let inbox = self.folder(acc, "INBOX");
        let mut s = self.session(acc).await;
        let r = rules::run_folder(&self.db(), &mut s, &acc.id, inbox)
            .await
            .unwrap();
        let _ = s.logout().await;
        r
    }
    fn flags(&self, acc: &Acc, mailbox: &str, subject: &str) -> Option<Vec<String>> {
        let mut st = acc.store.lock().unwrap();
        st.mailbox(mailbox)
            .messages
            .iter()
            .find(|m| String::from_utf8_lossy(&m.raw).contains(&format!("Subject: {subject}")))
            .map(|m| m.flags.clone())
    }
    fn save(&self, r: Rule) -> mailkern::Result<Rule> {
        self.db().run(|c| rules::save(c, r))
    }
}

fn c(field: Field, value: &str) -> Condition {
    Condition {
        field,
        value: value.into(),
    }
}

fn rule(name: &str, matching: Match, conditions: Vec<Condition>, actions: Vec<Action>) -> Rule {
    Rule {
        id: String::new(),
        name: name.into(),
        enabled: true,
        account_id: String::new(),
        matching,
        conditions,
        actions,
    }
}

#[tokio::test]
async fn ohne_konto_fuer_alle_konten() {
    let e = env().await;
    let r = e
        .save(rule(
            "Newsletter gelesen",
            Match::All,
            vec![c(Field::Subject, "newsletter")],
            vec![Action::MarkRead],
        ))
        .unwrap();
    assert!(r.account_id.is_empty());
    assert!(r.conditions.iter().all(|c| c.field != Field::Account));
    for acc in [&e.a, &e.b] {
        let rep = e.run_inbox(acc).await;
        assert_eq!((rep.rules, rep.messages, rep.errors), (1, 1, 0));
        let f = e.flags(acc, "INBOX", "Newsletter").unwrap();
        assert!(f.iter().any(|f| f == "\\Seen"), "{f:?}");
        let p = e.flags(acc, "INBOX", "Projekt").unwrap();
        assert!(!p.iter().any(|f| f == "\\Seen"));
    }
}

#[tokio::test]
async fn konto_bedingung_filtert_auch_bei_einer_der_bedingungen() {
    let e = env().await;
    e.save(rule(
        "Nur Alice",
        Match::Any,
        vec![
            c(Field::Account, &e.a.id),
            c(Field::Subject, "newsletter"),
            c(Field::From, "bob@"),
        ],
        vec![Action::MarkRead],
    ))
    .unwrap();
    let rep = e.run_inbox(&e.a).await;
    assert_eq!(rep.messages, 2);
    // Bei Bob greift die Regel nicht, obwohl andere Bedingungen passen.
    let rep = e.run_inbox(&e.b).await;
    assert_eq!((rep.rules, rep.messages), (0, 0));
    assert!(
        !e.flags(&e.b, "INBOX", "Newsletter")
            .unwrap()
            .iter()
            .any(|f| f == "\\Seen")
    );
}

#[tokio::test]
async fn verschieben_nur_mit_genau_dem_konto_des_ordners() {
    let e = env().await;
    let ablage_a = e.folder(&e.a, "Ablage");
    let mv = |conds: Vec<Condition>| {
        rule(
            "Ablegen",
            Match::All,
            conds,
            vec![Action::Move {
                folder_id: ablage_a,
            }],
        )
    };
    for (name, conds) in [
        ("ohne Konto", vec![c(Field::Subject, "newsletter")]),
        (
            "falsches Konto",
            vec![c(Field::Account, &e.b.id), c(Field::Subject, "newsletter")],
        ),
        (
            "zwei Konten",
            vec![
                c(Field::Account, &e.a.id),
                c(Field::Account, &e.b.id),
                c(Field::Subject, "newsletter"),
            ],
        ),
    ] {
        assert!(
            matches!(e.save(mv(conds)), Err(Error::InvalidInput(_))),
            "{name}"
        );
    }
    e.save(mv(vec![
        c(Field::Account, &e.a.id),
        c(Field::Subject, "newsletter"),
    ]))
    .unwrap();
    let rep = e.run_inbox(&e.a).await;
    assert_eq!((rep.messages, rep.errors), (1, 0));
    assert!(e.flags(&e.a, "Ablage", "Newsletter").is_some());
    assert_eq!(e.run_inbox(&e.b).await.messages, 0);
    assert!(e.flags(&e.b, "INBOX", "Newsletter").is_some());
}

#[tokio::test]
async fn pruefung_der_konto_bedingung() {
    let e = env().await;
    let ablage_b = e.folder(&e.b, "Ablage");
    for (name, conds, actions) in [
        (
            "unbekanntes Konto",
            vec![c(Field::Account, "fremd"), c(Field::Subject, "x")],
            vec![Action::MarkRead],
        ),
        (
            "doppelt",
            vec![
                c(Field::Account, &e.a.id),
                c(Field::Account, &e.a.id),
                c(Field::Subject, "x"),
            ],
            vec![Action::MarkRead],
        ),
        (
            "nur Konto",
            vec![c(Field::Account, &e.a.id)],
            vec![Action::MarkRead],
        ),
        (
            "Ordner-Bedingung außerhalb der Konten",
            vec![
                c(Field::Account, &e.a.id),
                c(Field::Folder, &ablage_b.to_string()),
            ],
            vec![Action::MarkRead],
        ),
        (
            "Spam mit Konto ohne Spam-Ordner",
            vec![c(Field::Account, &e.b.id), c(Field::Subject, "x")],
            vec![Action::Spam],
        ),
    ] {
        let r = e.save(rule(name, Match::All, conds, actions));
        assert!(
            matches!(r, Err(Error::InvalidInput(_)) | Err(Error::AccountNotFound)),
            "{name}: {r:?}"
        );
    }
    assert!(e.db().run(|c| rules::list(c)).unwrap().is_empty());
    // Ordner-Bedingung ohne Konto-Bedingung ist erlaubt.
    e.save(rule(
        "Ablage B",
        Match::All,
        vec![c(Field::Folder, &ablage_b.to_string())],
        vec![Action::MarkRead],
    ))
    .unwrap();
}

#[tokio::test]
async fn spam_fuer_alle_konten_ohne_spam_ordner_nur_markiert() {
    let e = env().await;
    e.save(rule(
        "Newsletter ist Spam",
        Match::All,
        vec![c(Field::Subject, "newsletter")],
        vec![Action::Spam],
    ))
    .unwrap();
    let rep = e.run_inbox(&e.a).await;
    assert_eq!((rep.messages, rep.errors), (1, 0));
    assert!(e.flags(&e.a, "Spam", "Newsletter").is_some());
    // Bob hat keinen Spam-Ordner: bleibt im Posteingang, aber $Junk.
    let rep = e.run_inbox(&e.b).await;
    assert_eq!((rep.messages, rep.errors), (1, 0));
    let f = e.flags(&e.b, "INBOX", "Newsletter").unwrap();
    assert!(f.iter().any(|f| f == "$Junk"), "{f:?}");
}

#[tokio::test]
async fn alte_regel_mit_konto_feld() {
    let e = env().await;
    let ablage_a = e.folder(&e.a, "Ablage");
    // Gespeichert wie vor #143.
    let alt = format!(
        r#"[{{"id":"r1","name":"Alt","enabled":true,"accountId":"{}","match":"all","conditions":[{{"field":"subject","value":"newsletter"}}],"actions":[{{"kind":"move","folderId":{ablage_a}}}]}}]"#,
        e.a.id
    );
    e.db()
        .run(|c| {
            c.execute(
                "INSERT INTO settings (key, value) VALUES ('rules', ?1)",
                [&alt],
            )?;
            Ok(())
        })
        .unwrap();
    let l = e.db().run(|c| rules::list(c)).unwrap();
    assert_eq!(l.len(), 1);
    assert!(l[0].account_id.is_empty());
    assert_eq!(l[0].conditions[0], c(Field::Account, &e.a.id));
    assert_eq!(l[0].accounts(), [e.a.id.as_str()]);
    // Gilt weiter nur für Alice, Speichern schreibt das neue Format.
    assert_eq!(e.run_inbox(&e.b).await.messages, 0);
    assert_eq!(e.run_inbox(&e.a).await.messages, 1);
    e.save(l[0].clone()).unwrap();
    let raw: String = e
        .db()
        .run(|c| {
            Ok(
                c.query_row("SELECT value FROM settings WHERE key = 'rules'", [], |r| {
                    r.get(0)
                })?,
            )
        })
        .unwrap();
    assert!(!raw.contains("accountId"), "{raw}");
    assert!(raw.contains(r#""field":"account""#), "{raw}");
}
