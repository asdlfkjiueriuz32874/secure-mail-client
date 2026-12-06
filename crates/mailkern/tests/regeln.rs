//! Regeln: Bedingungen, Aktionen (gelesen, Label, Spam, Verschieben),
//! Ausführung auf einen Ordner und für neue Nachrichten, Protokoll.
//! Nur synthetische Konten und Nachrichten.

use std::sync::Arc;

use mailkern::account::{self, NewAccount, Security, Server};
use mailkern::rules::{self, Action, Condition, Field, Match, Rule};
use mailkern::store::{self, Db, VaultDb};
use mailkern::tls::Trust;
use mailkern::{Error, imap, sync};
use testserver::imap::{Config, ImapServer, Misbehavior, Mode, Shared};
use testserver::{HOST, TestCa, random_secret};
use tresor::{KdfParams, Vault};

struct Env {
    _tmp: tempfile::TempDir,
    vault: Arc<Vault>,
    ca: TestCa,
    user: String,
    password: String,
    store: Shared,
    server: ImapServer,
    account: String,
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
    let ca = TestCa::new("Test-CA Regeln");
    let store: Shared = Default::default();
    {
        let mut st = store.lock().unwrap();
        st.create("Spam", &["\\Junk"]);
        st.create("Rechnungen", &[]);
        st.add(
            "INBOX",
            &mail("rechnung@shop.example.org", "Rechnung 4711", "Bitte zahlen"),
            &[],
        );
        st.add("INBOX", &mail("bob@example.org", "Projekt", "Hallo"), &[]);
    }
    let user = "alice@example.org".to_string();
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
    let db = VaultDb::new(vault.clone()).unwrap();
    let s = |h: &str| Server {
        host: h.into(),
        port: 993,
        security: Security::Tls,
    };
    let account = db
        .run(|c| {
            account::create(
                c,
                NewAccount {
                    name: "Alice".into(),
                    email: user.clone(),
                    username: user.clone(),
                    imap: s("imap.example.org"),
                    smtp: s("smtp.example.org"),
                },
            )
        })
        .unwrap()
        .id;
    let e = Env {
        _tmp: tmp,
        vault,
        ca,
        user,
        password,
        store,
        server,
        account,
    };
    e.sync().await;
    e
}

impl Env {
    fn db(&self) -> VaultDb {
        VaultDb::new(self.vault.clone()).unwrap()
    }
    async fn session(&self) -> imap::ImapSession {
        imap::connect(
            &Server {
                host: HOST.into(),
                port: self.server.port(),
                security: Security::Tls,
            },
            &self.user,
            &self.password,
            &Trust::Roots(vec![self.ca.root()]),
        )
        .await
        .unwrap()
    }
    async fn sync(&self) {
        let mut s = self.session().await;
        sync::sync_account(&mut s, &self.account, &self.db())
            .await
            .unwrap();
        let _ = s.logout().await;
    }
    fn folder_id(&self, name: &str) -> i64 {
        self.db()
            .run(|c| store::local_folders(c, &self.account))
            .unwrap()
            .into_iter()
            .find(|f| f.name == name)
            .unwrap()
            .id
    }
    fn rule(&self, name: &str, conds: Vec<Condition>, actions: Vec<Action>) -> Rule {
        Rule {
            id: String::new(),
            name: name.into(),
            enabled: true,
            account_id: self.account.clone(),
            matching: Match::All,
            conditions: conds,
            actions,
        }
    }
    fn server_box(&self, name: &str) -> Vec<(String, Vec<String>)> {
        let mut st = self.store.lock().unwrap();
        st.mailbox(name)
            .messages
            .iter()
            .map(|m| {
                (
                    String::from_utf8_lossy(&m.raw).into_owned(),
                    m.flags.clone(),
                )
            })
            .collect()
    }
}

fn mail(from: &str, subject: &str, text: &str) -> Vec<u8> {
    format!("From: {from}\r\nTo: alice@example.org\r\nSubject: {subject}\r\nMessage-ID: <{subject}@example.org>\r\n\r\n{text}\r\n")
        .into_bytes()
}

fn c(field: Field, value: &str) -> Condition {
    Condition {
        field,
        value: value.into(),
    }
}

#[tokio::test]
async fn regel_auf_ordner_anwenden() {
    let e = env().await;
    let rech = e.folder_id("Rechnungen");
    let r = e
        .db()
        .run(|cn| {
            rules::save(
                cn,
                e.rule(
                    "Rechnungen ablegen",
                    vec![c(Field::From, "RECHNUNG@shop"), c(Field::Text, "zahlen")],
                    vec![
                        Action::MarkRead,
                        Action::Label {
                            keyword: "Buchhaltung".into(),
                        },
                        Action::Move { folder_id: rech },
                    ],
                ),
            )
        })
        .unwrap();
    assert!(!r.id.is_empty());
    let inbox = e.folder_id("INBOX");
    let mut s = e.session().await;
    let rep = rules::run_folder(&e.db(), &mut s, &e.account, inbox)
        .await
        .unwrap();
    let _ = s.logout().await;
    assert_eq!((rep.rules, rep.messages, rep.errors), (1, 1, 0));
    let moved = e.server_box("Rechnungen");
    assert_eq!(moved.len(), 1);
    assert!(moved[0].0.contains("Rechnung 4711"));
    assert!(moved[0].1.contains(&"\\Seen".to_owned()));
    assert!(moved[0].1.contains(&"Buchhaltung".to_owned()));
    assert_eq!(e.server_box("INBOX").len(), 1);
    // Protokoll ohne Betreff oder Absender.
    let log = e.db().run(|cn| rules::log(cn)).unwrap();
    assert_eq!(log[0].rule, "Rechnungen ablegen");
    assert_eq!(log[0].messages, 1);
    let json = serde_json::to_string(&log).unwrap();
    assert!(!json.contains("4711") && !json.contains("shop.example.org"));
}

/// Regressionstest (Issue #73): Server, die auf `STORE` keine Markierungen
/// melden (z. B. Dovecot für schon gelesene Nachrichten), führten zu
/// „Der Server hat die Markierung nicht übernommen“; die Regel brach ab.
#[tokio::test]
async fn regel_mit_server_ohne_store_antwort() {
    let e = env().await;
    {
        let mut st = e.store.lock().unwrap();
        st.add(
            "INBOX",
            &mail(
                "rechnung@shop.example.org",
                "Rechnung 4712",
                "Schon gelesen",
            ),
            &["\\Seen"],
        );
        st.quiet_store = true;
    }
    e.sync().await;
    let rech = e.folder_id("Rechnungen");
    e.db()
        .run(|cn| {
            rules::save(
                cn,
                e.rule(
                    "Rechnungen ablegen",
                    vec![c(Field::From, "rechnung@shop")],
                    vec![
                        Action::MarkRead,
                        Action::Label {
                            keyword: "Buchhaltung".into(),
                        },
                        Action::Move { folder_id: rech },
                    ],
                ),
            )
        })
        .unwrap();
    let inbox = e.folder_id("INBOX");
    let mut s = e.session().await;
    let rep = rules::run_folder(&e.db(), &mut s, &e.account, inbox)
        .await
        .unwrap();
    let _ = s.logout().await;
    assert_eq!((rep.rules, rep.messages, rep.errors), (1, 2, 0));
    let moved = e.server_box("Rechnungen");
    assert_eq!(moved.len(), 2);
    for (_, flags) in &moved {
        assert!(flags.contains(&"\\Seen".to_owned()), "{flags:?}");
        assert!(flags.contains(&"Buchhaltung".to_owned()), "{flags:?}");
    }
    let log = e.db().run(|cn| rules::log(cn)).unwrap();
    assert!(log[0].error.is_none(), "{:?}", log[0].error);
}

#[tokio::test]
async fn neue_nachrichten_spam_und_abgeschaltete_regel() {
    let e = env().await;
    e.db()
        .run(|cn| {
            rules::save(
                cn,
                e.rule(
                    "Spam",
                    vec![c(Field::Subject, "Gewinn")],
                    vec![Action::Spam],
                ),
            )?;
            let mut off = e.rule(
                "Aus",
                vec![c(Field::Subject, "Gewinn")],
                vec![Action::MarkRead],
            );
            off.enabled = false;
            rules::save(cn, off)
        })
        .unwrap();
    // Neue Nachricht nach dem ersten Abgleich.
    e.store.lock().unwrap().add(
        "INBOX",
        &mail("x@spam.example.com", "Gewinn!", "Klick"),
        &[],
    );
    let mark = e
        .db()
        .run(|cn| mailkern::store::inbox_mark(cn, &e.account))
        .unwrap()
        .unwrap();
    let mut s = e.session().await;
    sync::sync_account(&mut s, &e.account, &e.db())
        .await
        .unwrap();
    let rep = rules::run_new(&e.db(), &mut s, &e.account, mark)
        .await
        .unwrap();
    let _ = s.logout().await;
    assert_eq!((rep.rules, rep.messages), (1, 1));
    let spam = e.server_box("Spam");
    assert_eq!(spam.len(), 1);
    assert!(spam[0].1.contains(&"$Junk".to_owned()));
    // Abgeschaltete Regel: nicht gelesen markiert.
    assert!(!spam[0].1.contains(&"\\Seen".to_owned()));
    // Bestehende Nachrichten blieben unberührt.
    assert_eq!(e.server_box("INBOX").len(), 2);
}

#[tokio::test]
async fn ungueltige_regeln() {
    let e = env().await;
    let rech = e.folder_id("Rechnungen");
    let bad = [
        e.rule("", vec![c(Field::From, "a")], vec![Action::MarkRead]),
        e.rule("Ohne Bedingung", vec![], vec![Action::MarkRead]),
        e.rule("Ohne Aktion", vec![c(Field::From, "a")], vec![]),
        e.rule(
            "Leerer Text",
            vec![c(Field::Subject, "  ")],
            vec![Action::MarkRead],
        ),
        e.rule(
            "Fremder Ordner",
            vec![c(Field::From, "a")],
            vec![Action::Move { folder_id: 999_999 }],
        ),
        e.rule(
            "Zwei Ziele",
            vec![c(Field::From, "a")],
            vec![Action::Spam, Action::Move { folder_id: rech }],
        ),
        e.rule(
            "Falsches Label",
            vec![c(Field::From, "a")],
            vec![Action::Label {
                keyword: "a(b".into(),
            }],
        ),
        Rule {
            account_id: "fremd".into(),
            ..e.rule(
                "Fremdes Konto",
                vec![c(Field::From, "a")],
                vec![Action::MarkRead],
            )
        },
    ];
    for r in bad {
        let name = r.name.clone();
        assert!(
            matches!(
                e.db().run(|cn| rules::save(cn, r)),
                Err(Error::InvalidInput(_)) | Err(Error::AccountNotFound)
            ),
            "{name}"
        );
    }
    assert!(e.db().run(|cn| rules::list(cn)).unwrap().is_empty());
}
