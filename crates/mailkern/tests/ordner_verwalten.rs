//! Ordner umbenennen (IMAP RENAME) und löschen (IMAP DELETE), #137.
//! Nur synthetische Konten und Nachrichten.

use std::sync::Arc;

use mailkern::account::{self, NewAccount, Security, Server};
use mailkern::store::{self, Db, VaultDb};
use mailkern::tls::Trust;
use mailkern::{Error, favorites, folders, imap, sync};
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
    let ca = TestCa::new("Test-CA Ordnerverwaltung");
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

impl Env {
    async fn rename(&self, id: i64, name: &str) -> mailkern::Result<()> {
        let plan = self
            .db()
            .run(|c| folders::plan_rename(c, &self.account, id, name))?;
        let mut s = self.session().await;
        let r = folders::rename(&self.db(), &mut s, &self.account, &plan).await;
        let _ = s.logout().await;
        r
    }
    async fn count(&self, id: i64) -> mailkern::Result<u32> {
        let plan = self
            .db()
            .run(|c| folders::plan_delete(c, &self.account, id))?;
        let mut s = self.session().await;
        let r = folders::server_count(&mut s, &plan).await;
        let _ = s.logout().await;
        r
    }
    async fn delete(&self, id: i64, confirmed: u32) -> mailkern::Result<()> {
        let plan = self
            .db()
            .run(|c| folders::plan_delete(c, &self.account, id))?;
        let mut s = self.session().await;
        let r = folders::delete(&self.db(), &mut s, &self.account, &plan, confirmed).await;
        let _ = s.logout().await;
        r
    }
    fn names(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .db()
            .run(|c| store::local_folders(c, &self.account))
            .unwrap()
            .into_iter()
            .map(|f| f.name)
            .collect();
        v.sort();
        v
    }
    fn server_names(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .store
            .lock()
            .unwrap()
            .mailboxes
            .iter()
            .map(|m| m.name.clone())
            .collect();
        v.sort();
        v
    }
    fn messages_in(&self, id: i64) -> i64 {
        self.db()
            .run(|c| {
                Ok(c.query_row(
                    "SELECT count(*) FROM messages WHERE folder_id = ?1",
                    [id],
                    |r| r.get(0),
                )?)
            })
            .unwrap()
    }
}

const MAIL: &[u8] = b"From: bob@example.org\r\nTo: alice@example.org\r\nSubject: Ablage\r\nMessage-ID: <a1@example.org>\r\n\r\nText\r\n";

#[tokio::test]
async fn umbenennen_nimmt_unterordner_und_nachrichten_mit() {
    let e = env().await;
    let inbox = e.folder_id("INBOX");
    let p = e.create(Some(inbox), "Projekte").await.unwrap();
    let k = e.create(Some(p), "Kunde").await.unwrap();
    e.store
        .lock()
        .unwrap()
        .add("INBOX/Projekte/Kunde", MAIL, &[]);
    e.sync().await;
    assert_eq!(e.messages_in(k), 1);

    e.rename(p, "Aufträge").await.expect("umbenennen");
    assert_eq!(
        e.names(),
        ["INBOX", "INBOX/Auftr&AOQ-ge", "INBOX/Auftr&AOQ-ge/Kunde"]
    );
    assert_eq!(e.server_names(), e.names());
    // Ordner-IDs bleiben, Nachrichten hängen weiter am Unterordner.
    assert_eq!(e.folder_id("INBOX/Auftr&AOQ-ge"), p);
    assert_eq!(e.folder_id("INBOX/Auftr&AOQ-ge/Kunde"), k);
    assert_eq!(e.messages_in(k), 1);
    // Abo folgt dem neuen Namen.
    let sub = e.store.lock().unwrap().subscribed.clone();
    assert!(sub.contains(&"INBOX/Auftr&AOQ-ge".to_string()), "{sub:?}");
    assert!(!sub.contains(&"INBOX/Projekte".to_string()), "{sub:?}");
    // Nächster Abgleich ändert nichts mehr.
    e.sync().await;
    assert_eq!(e.folder_id("INBOX/Auftr&AOQ-ge/Kunde"), k);
    assert_eq!(e.messages_in(k), 1);
}

#[tokio::test]
async fn umbenennen_negativfaelle() {
    let e = env().await;
    let inbox = e.folder_id("INBOX");
    let a = e.create(Some(inbox), "A").await.unwrap();
    e.create(Some(inbox), "B").await.unwrap();
    let before = e.server_names();
    let invalid = |r: mailkern::Result<()>| matches!(r, Err(Error::InvalidInput(_)));
    // Spezialordner
    assert!(invalid(e.rename(inbox, "Eingang").await));
    // vergeben, unverändert, Trenner, Platzhalter, Steuerzeichen, leer
    for bad in ["B", "A", "x/y", "x*", "x%", "x\ny", "  "] {
        assert!(invalid(e.rename(a, bad).await), "{bad:?}");
    }
    // fremdes Konto bzw. unbekannter Ordner
    assert!(matches!(
        e.db().run(|c| folders::plan_rename(c, "fremd", a, "C")),
        Err(Error::NotFound)
    ));
    assert!(matches!(e.rename(9999, "C").await, Err(Error::NotFound)));
    // Server lehnt ab: lokal bleibt alles
    e.store.lock().unwrap().folder_ops_fail = true;
    assert!(invalid(e.rename(a, "C").await));
    assert_eq!(e.server_names(), before);
    assert_eq!(e.names(), before);
}

#[tokio::test]
async fn loeschen_mit_bestaetigter_anzahl() {
    let e = env().await;
    let inbox = e.folder_id("INBOX");
    let alt = e.create(Some(inbox), "Alt").await.unwrap();
    e.store.lock().unwrap().add("INBOX/Alt", MAIL, &[]);
    e.sync().await;
    e.db()
        .run(|c| {
            favorites::set(
                c,
                &[favorites::Favorite {
                    account_id: e.account.clone(),
                    folder_id: alt,
                }],
            )
        })
        .unwrap();
    assert_eq!(e.count(alt).await.unwrap(), 1);

    // Veraltete Bestätigung (0 statt 1): nichts gelöscht.
    assert!(matches!(
        e.delete(alt, 0).await,
        Err(Error::InvalidInput(_))
    ));
    assert!(e.server_names().contains(&"INBOX/Alt".to_string()));
    assert_eq!(e.messages_in(alt), 1);

    e.delete(alt, 1).await.expect("löschen");
    assert_eq!(e.server_names(), ["INBOX"]);
    assert_eq!(e.names(), ["INBOX"]);
    assert_eq!(e.messages_in(alt), 0);
    assert!(e.db().run(|c| favorites::list(c)).unwrap().is_empty());
}

#[tokio::test]
async fn loeschen_negativfaelle() {
    let e = env().await;
    let inbox = e.folder_id("INBOX");
    let p = e.create(Some(inbox), "Projekte").await.unwrap();
    let k = e.create(Some(p), "Kunde").await.unwrap();
    let invalid = |r: mailkern::Result<()>| matches!(r, Err(Error::InvalidInput(_)));
    // Spezialordner und Ordner mit Unterordnern
    assert!(invalid(e.delete(inbox, 0).await));
    assert!(invalid(e.delete(p, 0).await));
    // fremdes Konto
    assert!(matches!(
        e.db().run(|c| folders::plan_delete(c, "fremd", k)),
        Err(Error::NotFound)
    ));
    // Server lehnt ab: lokal bleibt der Ordner
    e.store.lock().unwrap().folder_ops_fail = true;
    assert!(invalid(e.delete(k, 0).await));
    assert!(e.names().contains(&"INBOX/Projekte/Kunde".to_string()));
    // Danach: erst Unterordner, dann Oberordner
    e.store.lock().unwrap().folder_ops_fail = false;
    e.delete(k, 0).await.expect("Unterordner");
    e.delete(p, 0).await.expect("Oberordner");
    assert_eq!(e.names(), ["INBOX"]);
}

#[tokio::test]
async fn spezialordner_sind_geschuetzt() {
    let e = env().await;
    e.store.lock().unwrap().create("Gesendet", &["\\Sent"]);
    e.store.lock().unwrap().create("Papierkorb", &["\\Trash"]);
    e.sync().await;
    for n in ["Gesendet", "Papierkorb"] {
        let id = e.folder_id(n);
        assert!(
            matches!(e.rename(id, "Anders").await, Err(Error::InvalidInput(_))),
            "{n}"
        );
        assert!(
            matches!(e.delete(id, 0).await, Err(Error::InvalidInput(_))),
            "{n}"
        );
    }
    assert!(e.server_names().contains(&"Gesendet".to_string()));
}
