//! Feature 37: Regeln mit Spam-Score und „Virus erkannt“ aus Kopfzeilen.
//! Auswertung lokal aus der gespeicherten Rohnachricht; es zählt das erste
//! Vorkommen einer Kopfzeile (vom annehmenden Server). Negativfälle:
//! gefälschte Kopfzeile weiter unten, ungültige Bedingungen.
//! Nur synthetische Konten und Nachrichten (SpamAssassin-/ClamAV-Stil).

use std::sync::Arc;

use mailkern::account::{self, NewAccount, Security, Server};
use mailkern::rules::{self, Action, Condition, Field, Match, Rule};
use mailkern::store::{self, Db, VaultDb};
use mailkern::tls::Trust;
use mailkern::{Error, imap, sync};
use testserver::imap::{Config, ImapServer, Misbehavior, Mode, Shared};
use testserver::{HOST, TestCa, random_secret};
use tresor::{KdfParams, Vault};

fn mail(subject: &str, extra: &str) -> Vec<u8> {
    format!(
        "{extra}From: bob@example.org\r\nTo: alice@example.org\r\nSubject: {subject}\r\nMessage-ID: <{subject}@example.org>\r\n\r\nText\r\n"
    )
    .into_bytes()
}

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
    let ca = TestCa::new("Test-CA Regeln Spam");
    let store: Shared = Default::default();
    {
        let mut st = store.lock().unwrap();
        st.create("Spam", &["\\Junk"]);
        st.add(
            "INBOX",
            &mail(
                "Hoch",
                "X-Spam-Status: Yes, score=7.3 required=5.0 tests=BAYES_99\r\n\tautolearn=no\r\nX-Spam-Level: *******\r\n",
            ),
            &[],
        );
        st.add(
            "INBOX",
            &mail("Niedrig", "X-Spam-Status: No, score=-0.4 required=5.0\r\n"),
            &[],
        );
        // Absender setzt selbst einen niedrigen Score, der Server setzt oben
        // seinen hohen: nur der obere zählt.
        st.add(
            "INBOX",
            &mail(
                "Gefaelscht",
                "X-Spam-Score: 9.1\r\nX-Original: x\r\nX-Spam-Score: -50\r\n",
            ),
            &[],
        );
        st.add(
            "INBOX",
            &mail(
                "Virus",
                "X-Virus-Status: Infected (Eicar-Test-Signature)\r\n",
            ),
            &[],
        );
        st.add(
            "INBOX",
            &mail(
                "Sauber",
                "X-Virus-Status: No\r\nX-Virus-Scanned: ClamAV\r\n",
            ),
            &[],
        );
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
    let mut sess = e.session().await;
    sync::sync_account(&mut sess, &e.account, &e.db())
        .await
        .unwrap();
    let _ = sess.logout().await;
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
    fn inbox(&self) -> i64 {
        self.db()
            .run(|c| store::local_folders(c, &self.account))
            .unwrap()
            .into_iter()
            .find(|f| f.name == "INBOX")
            .unwrap()
            .id
    }
    fn rule(&self, field: Field, value: &str, actions: Vec<Action>) -> Rule {
        Rule {
            id: String::new(),
            name: "Spam".into(),
            enabled: true,
            account_id: self.account.clone(),
            matching: Match::All,
            conditions: vec![Condition {
                field,
                value: value.into(),
            }],
            actions,
        }
    }
    async fn run(&self, r: Rule) -> usize {
        let saved = self.db().run(|c| rules::save(c, r)).unwrap();
        let mut s = self.session().await;
        let rep = rules::run_folder(&self.db(), &mut s, &self.account, self.inbox())
            .await
            .unwrap();
        let _ = s.logout().await;
        self.db().run(|c| rules::delete(c, &saved.id)).unwrap();
        rep.messages
    }
    fn subjects(&self, name: &str) -> Vec<String> {
        let mut st = self.store.lock().unwrap();
        let mut v: Vec<String> = st
            .mailbox(name)
            .messages
            .iter()
            .filter_map(|m| {
                String::from_utf8_lossy(&m.raw)
                    .lines()
                    .find_map(|l| l.strip_prefix("Subject: ").map(str::to_owned))
            })
            .collect();
        v.sort();
        v
    }
}

#[tokio::test]
async fn score_und_virus_aus_kopfzeilen() {
    let e = env().await;
    // Score ≥ 5 aus `X-Spam-Status` (score=) → Spam-Ordner.
    let n = e
        .run(e.rule(Field::SpamScore, "X-Spam-Status|ge|5", vec![Action::Spam]))
        .await;
    assert_eq!(n, 1);
    assert_eq!(e.subjects("Spam"), ["Hoch"]);
    // Erstes Vorkommen zählt: gefälschter Wert weiter unten wird ignoriert.
    let n = e
        .run(e.rule(
            Field::SpamScore,
            "X-Spam-Score|ge|9",
            vec![Action::Label {
                keyword: "Verdacht".into(),
            }],
        ))
        .await;
    assert_eq!(n, 1);
    let n = e
        .run(e.rule(
            Field::SpamScore,
            "x-spam-score|le|0",
            vec![Action::MarkRead],
        ))
        .await;
    assert_eq!(n, 0);
    // Virus erkannt: nur „Infected“, nicht „No“ oder nur „X-Virus-Scanned“.
    let n = e
        .run(e.rule(
            Field::Virus,
            "X-Virus-Status",
            vec![Action::Label {
                keyword: "Virus".into(),
            }],
        ))
        .await;
    assert_eq!(n, 1);
    let n = e
        .run(e.rule(Field::Virus, "X-Virus-Scanned", vec![Action::MarkRead]))
        .await;
    assert_eq!(n, 0);
}

#[tokio::test]
async fn ungueltige_bedingungen() {
    let e = env().await;
    for v in [
        "",
        "X-Spam-Score",
        "X-Spam-Score|gt|5",
        "X-Spam-Score|ge|fünf",
        "X-Spam-Score|ge|NaN",
        "X-Spam-Score|ge|inf",
        "X-Spam-Score|ge|5|x",
        "X Spam|ge|5",
        "X-Spam:Score|ge|5",
        "X-Spam-Score|ge|100000",
    ] {
        let r = e.rule(Field::SpamScore, v, vec![Action::MarkRead]);
        assert!(
            matches!(
                e.db().run(|c| rules::save(c, r)),
                Err(Error::InvalidInput(_))
            ),
            "{v}"
        );
    }
    for v in ["", "X Virus", "X-Virus\r\nBcc", &"A".repeat(65)] {
        let r = e.rule(Field::Virus, v, vec![Action::MarkRead]);
        assert!(
            matches!(
                e.db().run(|c| rules::save(c, r)),
                Err(Error::InvalidInput(_))
            ),
            "{v}"
        );
    }
}

#[test]
fn score_lesen() {
    assert_eq!(rules::spam_score("5.2"), Some(5.2));
    assert_eq!(rules::spam_score("Yes, score=7.3 required=5.0"), Some(7.3));
    assert_eq!(rules::spam_score("No, hits=-1.5 required=5"), Some(-1.5));
    assert_eq!(rules::spam_score("*****"), Some(5.0));
    assert_eq!(rules::spam_score(""), None);
    assert_eq!(rules::spam_score("Yes"), None);
    assert_eq!(rules::spam_score("score=NaN"), None);
    assert!(rules::virus_found("Yes"));
    assert!(rules::virus_found("INFECTED: Eicar"));
    assert!(rules::virus_found("clamav: Eicar-Test-Signature FOUND"));
    assert!(!rules::virus_found("No"));
    assert!(!rules::virus_found("Clean"));
    let kopf = "X-A: 1\r\nX-Spam-Status: Yes,\r\n score=9.9\r\nX-Spam-Status: No, score=0\r\n";
    assert_eq!(
        rules::first_header(kopf, "x-spam-status").as_deref(),
        Some("Yes, score=9.9")
    );
    assert_eq!(rules::first_header(kopf, "X-Fehlt"), None);
}
