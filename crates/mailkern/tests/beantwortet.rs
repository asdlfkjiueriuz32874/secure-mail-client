//! Beantwortet/Weitergeleitet (#152): Markierung erst nach Annahme durch
//! den SMTP-Server, lokal sofort, an den IMAP-Server beim Abgleich; ein
//! Server ohne eigene Schlüsselwörter stoppt den Abgleich nicht.
//! Nur synthetische Konten und Nachrichten.

use std::sync::Arc;

use mailkern::account::{self, Account, NewAccount, Security, Server};
use mailkern::send::{self, Draft, Mark, Status};
use mailkern::store::{self, Db, VaultDb};
use mailkern::tls::Trust;
use mailkern::{imap, sync};
use testserver::imap::{self as fake_imap, ImapServer, Shared};
use testserver::smtp::{self as fake_smtp, Misbehavior, SmtpServer};
use testserver::{HOST, TestCa, random_secret};
use tresor::{KdfParams, Vault};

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

const USER: &str = "alice@example.org";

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
    let ca = TestCa::new("Test-CA Beantwortet");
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
    fn inbox(&self) -> i64 {
        self.db()
            .run(|c| store::local_folders(c, &self.account.id))
            .unwrap()
            .into_iter()
            .find(|f| f.name == "INBOX")
            .unwrap()
            .id
    }
    fn row(&self) -> store::MessageRow {
        let inbox = self.inbox();
        self.db()
            .run(|c| store::list_messages(c, &self.account.id, inbox, 0, 50))
            .unwrap()
            .remove(0)
    }
    fn server_flags(&self) -> Vec<String> {
        let mut st = self.store.lock().unwrap();
        st.mailbox("INBOX").messages[0].flags.clone()
    }
    /// Antwort bzw. Weiterleitung senden; Markierung für die Nachricht.
    async fn send(&self, mark: Mark) -> Status {
        let m = self.row().id;
        let out = send::build(
            &self.account,
            Draft {
                to: vec!["bob@example.org".into()],
                subject: "Re: Frage".into(),
                body: "Antwort".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let ids = self
            .db()
            .run(|c| {
                send::enqueue_with_draft(
                    c,
                    &self.account.id,
                    std::slice::from_ref(&out),
                    None,
                    Some((m, mark)),
                )
            })
            .unwrap();
        // Vor der Annahme: keine Markierung.
        let r = self.row();
        assert!(!r.answered && !r.forwarded);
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
async fn beantwortet_lokal_und_am_server() {
    let e = env(Misbehavior::None).await;
    assert_eq!(e.send(Mark::Answered).await, Status::Accepted);
    assert!(e.row().answered);
    assert!(!e.server_flags().contains(&"\\Answered".to_owned()));
    // Markierungen vom Server (noch ohne \Answered) überschreiben die
    // Vormerkung nicht.
    let inbox = e.inbox();
    let (uidvalidity, pending) = e
        .db()
        .run(|c| store::pending_flags(c, &e.account.id, inbox))
        .unwrap();
    assert_eq!(pending.len(), 1);
    let uid = pending[0].0;
    e.db()
        .run(|c| {
            store::update_flags(
                c,
                &e.account.id,
                inbox,
                uidvalidity.unwrap(),
                &[(uid, String::new())],
            )
        })
        .unwrap();
    assert!(e.row().answered);
    // Abgleich: erst an den Server, dann bleibt sie dort und lokal.
    e.sync().await.unwrap();
    assert!(e.server_flags().contains(&"\\Answered".to_owned()));
    assert!(e.row().answered);
    e.sync().await.unwrap();
    assert!(e.row().answered);
}

#[tokio::test]
async fn weitergeleitet() {
    let e = env(Misbehavior::None).await;
    assert_eq!(e.send(Mark::Forwarded).await, Status::Accepted);
    let r = e.row();
    assert!(r.forwarded && !r.answered);
    // Kein Label: Schlüsselwörter mit „$“ sind Systemmarkierungen.
    assert!(r.labels.is_empty());
    e.sync().await.unwrap();
    assert!(e.server_flags().contains(&"$Forwarded".to_owned()));
    assert!(e.row().forwarded);
}

#[tokio::test]
async fn server_ohne_schluesselwoerter_stoppt_abgleich_nicht() {
    let e = env(Misbehavior::None).await;
    e.store.lock().unwrap().no_keywords = true;
    assert_eq!(e.send(Mark::Forwarded).await, Status::Accepted);
    assert!(e.row().forwarded);
    // Der Server lehnt `$Forwarded` ab: Abgleich läuft trotzdem durch.
    e.sync().await.unwrap();
    assert!(!e.server_flags().contains(&"$Forwarded".to_owned()));
    e.sync().await.unwrap();
}

#[tokio::test]
async fn abgelehnt_markiert_nichts() {
    let e = env(Misbehavior::RejectData).await;
    assert_eq!(e.send(Mark::Answered).await, Status::Rejected);
    assert!(!e.row().answered);
    e.sync().await.unwrap();
    assert!(!e.server_flags().contains(&"\\Answered".to_owned()));
}

#[tokio::test]
async fn markierung_nur_mit_bekanntem_wert() {
    let e = env(Misbehavior::None).await;
    let m = e.row().id;
    for bad in ["\\Seen", "\\Deleted", "$Junk", "Wichtig", ""] {
        assert!(
            e.db().run(|c| store::mark_flag(c, m, bad)).is_err(),
            "{bad}"
        );
    }
    // Gelöschte Nachricht: nichts zu tun.
    assert_eq!(
        e.db()
            .run(|c| store::mark_flag(c, m + 1000, "\\Answered"))
            .unwrap(),
        None
    );
    assert!(!e.row().answered);
}
