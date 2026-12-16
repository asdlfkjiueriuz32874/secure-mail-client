//! Reaktion markiert die Originalnachricht als beantwortet (#167): wie bei
//! einer Antwort erst nach Annahme durch den SMTP-Server, lokal sofort, an
//! den IMAP-Server beim Abgleich. Abgelehnt: keine Markierung.
//! Nur synthetische Konten und Nachrichten.

use std::sync::Arc;

use mailkern::account::{self, Account, NewAccount, Security, Server};
use mailkern::reactions;
use mailkern::send::{self, KeySet, Protection, ReactionDraft, Status};
use mailkern::store::{self, Db, VaultDb};
use mailkern::tls::Trust;
use mailkern::{imap, sync};
use testserver::imap::{self as fake_imap, ImapServer, Shared};
use testserver::smtp::{self as fake_smtp, Misbehavior, SmtpServer};
use testserver::{HOST, TestCa, random_secret};
use tresor::{KdfParams, Vault};

const USER: &str = "alice@example.org";

struct Env {
    _tmp: tempfile::TempDir,
    vault: Arc<Vault>,
    ca: TestCa,
    password: String,
    store: Shared,
    _imap: ImapServer,
    _smtp: SmtpServer,
    account: Account,
}

async fn env(smtp: Misbehavior) -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let vault = Arc::new(
        Vault::create(
            &tmp.path().join("t"),
            &random_secret(),
            KdfParams::RECOMMENDED,
        )
        .unwrap(),
    );
    let ca = TestCa::new("Test-CA Reaktion beantwortet");
    let password = random_secret();
    let store: Shared = Default::default();
    store.lock().unwrap().add(
        "INBOX",
        b"From: bob@example.org\r\nTo: alice@example.org\r\nSubject: Frage\r\nMessage-ID: <f1@example.org>\r\n\r\nText\r\n",
        &[],
    );
    let imap = ImapServer::start(fake_imap::Config {
        mode: fake_imap::Mode::ImplicitTls,
        tls: ca.server_config(&[HOST]),
        user: USER.into(),
        password: password.clone(),
        misbehavior: fake_imap::Misbehavior::None,
        store: store.clone(),
    })
    .await;
    let smtp_srv = SmtpServer::start(fake_smtp::Config {
        mode: fake_smtp::Mode::ImplicitTls,
        tls: ca.server_config(&[HOST]),
        user: USER.into(),
        password: password.clone(),
        misbehavior: smtp,
    })
    .await;
    let srv = |port| Server {
        host: HOST.into(),
        port,
        security: Security::Tls,
    };
    let db = VaultDb::new(vault.clone()).unwrap();
    let account = db
        .run(|c| {
            account::create(
                c,
                NewAccount {
                    name: "Alice".into(),
                    email: USER.into(),
                    username: USER.into(),
                    imap: srv(imap.port()),
                    smtp: srv(smtp_srv.port()),
                },
            )
        })
        .unwrap();
    let e = Env {
        _tmp: tmp,
        vault,
        ca,
        password,
        store,
        _imap: imap,
        _smtp: smtp_srv,
        account,
    };
    e.sync().await.unwrap();
    e
}

impl Env {
    fn db(&self) -> VaultDb {
        VaultDb::new(self.vault.clone()).unwrap()
    }
    fn trust(&self) -> Trust {
        Trust::Roots(vec![self.ca.root()])
    }
    async fn sync(&self) -> mailkern::Result<()> {
        let mut s = imap::connect(&self.account.imap, USER, &self.password, &self.trust()).await?;
        let r = sync::sync_account(&mut s, &self.account.id, &self.db()).await;
        let _ = s.logout().await;
        r.map(|_| ())
    }
    fn row(&self) -> store::MessageRow {
        let inbox = self
            .db()
            .run(|c| store::local_folders(c, &self.account.id))
            .unwrap()
            .into_iter()
            .find(|f| f.name == "INBOX")
            .unwrap()
            .id;
        self.db()
            .run(|c| store::list_messages(c, &self.account.id, inbox, 0, 50))
            .unwrap()
            .into_iter()
            .find(|m| m.subject == "Frage")
            .unwrap()
    }
    fn server_flags(&self) -> Vec<String> {
        let mut st = self.store.lock().unwrap();
        st.mailbox("INBOX").messages[0].flags.clone()
    }
    /// Reaktion auf die Originalnachricht senden (wie der Tauri-Befehl).
    async fn react(&self, emoji: &str) -> Status {
        let original = self.row().id;
        let out = send::compose_reaction(
            &self.account,
            ReactionDraft {
                to: vec!["bob@example.org".into()],
                subject: "Re: Frage".into(),
                in_reply_to: "<f1@example.org>".into(),
                references: vec!["<f1@example.org>".into()],
                emoji: emoji.into(),
            },
            Protection::default(),
            false,
            &KeySet::default(),
        )
        .unwrap();
        let ids = self
            .db()
            .run(|c| {
                reactions::enqueue(
                    c,
                    &self.account.id,
                    &out,
                    "<f1@example.org>",
                    emoji,
                    original,
                )
            })
            .unwrap();
        // Vor der Annahme: kein Pfeil.
        assert!(!self.row().answered);
        send::deliver(
            &self.db(),
            &self.account,
            &self.password,
            &self.trust(),
            ids[0],
        )
        .await
        .unwrap()
    }
}

#[tokio::test]
async fn reaktion_markiert_als_beantwortet_lokal_und_am_server() {
    let e = env(Misbehavior::None).await;
    assert_eq!(e.react("👍").await, Status::Accepted);
    let r = e.row();
    assert!(r.answered && !r.forwarded);
    assert!(!e.server_flags().contains(&"\\Answered".to_owned()));
    e.sync().await.unwrap();
    assert!(e.server_flags().contains(&"\\Answered".to_owned()));
    assert!(e.row().answered);
}

/// Negativfall: Lehnt der SMTP-Server ab, bleibt die Nachricht unmarkiert,
/// lokal wie am Server.
#[tokio::test]
async fn abgelehnte_reaktion_markiert_nichts() {
    let e = env(Misbehavior::RejectData).await;
    assert_eq!(e.react("🎉").await, Status::Rejected);
    assert!(!e.row().answered);
    e.sync().await.unwrap();
    assert!(!e.server_flags().contains(&"\\Answered".to_owned()));
    assert!(!e.row().answered);
}
