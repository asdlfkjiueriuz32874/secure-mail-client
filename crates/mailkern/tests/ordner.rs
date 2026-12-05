//! Ordner anlegen (IMAP CREATE + SUBSCRIBE) und Nachrichten hineinschieben.
//! Nur synthetische Konten und Nachrichten.

use std::sync::Arc;

use mailkern::account::{self, NewAccount, Security, Server};
use mailkern::store::{self, Db, VaultDb};
use mailkern::tls::Trust;
use mailkern::{Error, actions, folders, imap, sync};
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
    let ca = TestCa::new("Test-CA Ordner");
    let store: Shared = Default::default();
    store.lock().unwrap().add(
        "INBOX",
        b"From: bob@example.org\r\nTo: alice@example.org\r\nSubject: Projekt\r\nMessage-ID: <p1@example.org>\r\n\r\nText\r\n",
        &[],
    );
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
    async fn create(&self, parent: Option<i64>, name: &str) -> mailkern::Result<i64> {
        let (full, delim) = self
            .db()
            .run(|c| folders::plan_create(c, &self.account, parent, name))?;
        let mut s = self.session().await;
        let r = folders::create(&self.db(), &mut s, &self.account, &full, delim.as_deref()).await;
        let _ = s.logout().await;
        r
    }
}

#[tokio::test]
async fn unterordner_anlegen_und_hineinschieben() {
    let e = env().await;
    let inbox = e.folder_id("INBOX");
    let id = e
        .create(Some(inbox), "Projekte Müller")
        .await
        .expect("anlegen");
    let full = "INBOX/Projekte M&APw-ller";
    {
        let st = e.store.lock().unwrap();
        assert!(st.mailboxes.iter().any(|m| m.name == full));
        assert!(st.subscribed.iter().any(|n| n == full));
    }
    // Lokal sofort sichtbar, Anzeige dekodiert.
    let view = e.db().run(|c| store::list_folders(c, &e.account)).unwrap();
    let f = view.iter().find(|f| f.id == id).unwrap();
    assert_eq!(f.display_name, "INBOX/Projekte Müller");
    assert!(f.selectable);
    // Nach dem Abgleich bleibt es derselbe Ordner.
    e.sync().await;
    assert_eq!(e.folder_id(full), id);

    // Nachricht hineinschieben (UID MOVE).
    let msg = e
        .db()
        .run(|c| store::list_messages(c, &e.account, inbox, 0, 50))
        .unwrap()[0]
        .id;
    let plan = e
        .db()
        .run(|c| actions::move_plan(c, &e.account, inbox, &[msg], id))
        .unwrap();
    let mut s = e.session().await;
    assert_eq!(
        actions::execute_move(&e.db(), &mut s, &e.account, &plan)
            .await
            .unwrap(),
        1
    );
    let _ = s.logout().await;
    let st = e.store.lock().unwrap();
    assert_eq!(
        st.mailboxes
            .iter()
            .find(|m| m.name == full)
            .unwrap()
            .messages
            .len(),
        1
    );
    assert_eq!(
        st.mailboxes
            .iter()
            .find(|m| m.name == "INBOX")
            .unwrap()
            .messages
            .len(),
        0
    );
}

#[tokio::test]
async fn oberste_ebene_und_doppelte_namen() {
    let e = env().await;
    e.create(None, "Rechnungen").await.expect("anlegen");
    assert!(
        e.store
            .lock()
            .unwrap()
            .mailboxes
            .iter()
            .any(|m| m.name == "Rechnungen")
    );
    // Lokal schon vorhanden: abgelehnt, ohne Serverbefehl.
    let before = e.store.lock().unwrap().write_commands;
    assert!(matches!(
        e.create(None, "Rechnungen").await,
        Err(Error::InvalidInput(_))
    ));
    assert_eq!(e.store.lock().unwrap().write_commands, before);
    // Auf dem Server vorhanden, lokal (noch) nicht: Server lehnt ab.
    e.store.lock().unwrap().create("Alt", &[]);
    assert!(matches!(
        e.create(None, "Alt").await,
        Err(Error::InvalidInput(_))
    ));
}

#[tokio::test]
async fn ungueltige_namen_und_fremde_ordner() {
    let e = env().await;
    let inbox = e.folder_id("INBOX");
    let before = e.store.lock().unwrap().write_commands;
    for bad in ["", "a/b", "x*", "zeile\r\numbruch", "INBOX"] {
        assert!(
            matches!(
                e.create(Some(inbox), bad).await,
                Err(Error::InvalidInput(_))
            ),
            "{bad:?}"
        );
    }
    // Ordner-ID eines anderen Kontos bzw. unbekannt.
    assert!(matches!(
        e.create(Some(999_999), "X").await,
        Err(Error::NotFound)
    ));
    assert_eq!(e.store.lock().unwrap().write_commands, before);
}
