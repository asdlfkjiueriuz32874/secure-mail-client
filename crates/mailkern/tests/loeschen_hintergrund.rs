//! Löschen im Hintergrund (#147): lokal sofort, der Server folgt beim
//! Abgleich; vorgemerkte Nachrichten werden nicht erneut geladen; abgelehnte
//! Aufträge verfallen und die Nachricht kommt zurück. Nur synthetische Daten.

use std::sync::Arc;

use mailkern::account::{self, NewAccount, Security, Server};
use mailkern::remove::{self, Outcome};
use mailkern::store::{self, Db, VaultDb};
use mailkern::tls::Trust;
use mailkern::{Error, imap, sync};
use testserver::imap::{Config, ImapServer, Misbehavior, Mode, Shared};
use testserver::{HOST, TestCa, random_secret};
use tresor::{KdfParams, Vault};

fn mail(nr: u32) -> Vec<u8> {
    format!(
        "From: absender{nr}@example.org\r\nTo: alice@example.org\r\nSubject: Nachricht {nr}\r\nMessage-ID: <{nr}@example.org>\r\n\r\nText {nr}\r\n"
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

async fn env(mit_papierkorb: bool) -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let vault = Arc::new(
        Vault::create(
            &tmp.path().join("t"),
            &random_secret(),
            KdfParams::RECOMMENDED,
        )
        .unwrap(),
    );
    let ca = TestCa::new("Test-CA Löschen Hintergrund");
    let store: Shared = Default::default();
    {
        let mut st = store.lock().unwrap();
        if mit_papierkorb {
            st.create("Papierkorb", &["\\Trash"]);
        }
        for nr in 1..=3 {
            st.add("INBOX", &mail(nr), &[]);
        }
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
        self.try_sync().await.unwrap();
    }

    async fn try_sync(&self) -> mailkern::Result<sync::Report> {
        let mut s = self.session().await;
        let r = sync::sync_account(&mut s, &self.account, &self.db()).await;
        let _ = s.logout().await;
        r
    }

    fn folder(&self, name: &str) -> i64 {
        self.db()
            .run(|c| store::local_folders(c, &self.account))
            .unwrap()
            .into_iter()
            .find(|f| f.name == name)
            .unwrap()
            .id
    }

    /// Lokale Nachrichten-ID zu einer Betreffnummer.
    fn message(&self, folder: &str, nr: u32) -> i64 {
        let f = self.folder(folder);
        self.db()
            .run(|c| store::list_messages(c, &self.account, f, 0, 100))
            .unwrap()
            .into_iter()
            .find(|m| m.subject == format!("Nachricht {nr}"))
            .unwrap()
            .id
    }

    fn local_count(&self, folder: &str) -> usize {
        let f = self.folder(folder);
        self.db()
            .run(|c| store::list_messages(c, &self.account, f, 0, 100))
            .unwrap()
            .len()
    }

    fn server_subjects(&self, folder: &str) -> Vec<String> {
        let mut st = self.store.lock().unwrap();
        st.mailbox(folder)
            .messages
            .iter()
            .map(|m| {
                let t = String::from_utf8_lossy(&m.raw);
                t.lines()
                    .find(|l| l.starts_with("Subject: "))
                    .unwrap()
                    .trim_start_matches("Subject: ")
                    .to_owned()
            })
            .collect()
    }

    /// Löschen wie die App: vormerken, lokal sofort entfernen.
    fn vormerken(&self, folder: &str, ids: &[i64], endgueltig: bool) -> mailkern::Result<Outcome> {
        let f = self.folder(folder);
        let plan = self
            .db()
            .run(|c| remove::plan(c, &self.account, f, ids, endgueltig))?;
        self.db().run(|c| remove::enqueue(c, &self.account, &plan))
    }

    fn pending(&self) -> usize {
        self.db()
            .run(|c| remove::pending_count(c, &self.account))
            .unwrap()
    }
}

#[tokio::test]
async fn lokal_sofort_server_beim_abgleich() {
    let e = env(true).await;
    let id = e.message("INBOX", 2);
    let writes = e.store.lock().unwrap().write_commands;
    // Kein Serverkontakt beim Löschen selbst.
    assert_eq!(
        e.vormerken("INBOX", &[id], false).unwrap(),
        Outcome::MovedToTrash(1)
    );
    assert_eq!(e.store.lock().unwrap().write_commands, writes);
    assert_eq!(e.local_count("INBOX"), 2);
    assert_eq!(e.server_subjects("INBOX").len(), 3);
    assert_eq!(e.pending(), 1);
    // Abgleich: erst senden, dann abgleichen; nicht erneut geladen.
    e.sync().await;
    assert_eq!(e.pending(), 0);
    assert_eq!(e.server_subjects("INBOX"), ["Nachricht 1", "Nachricht 3"]);
    assert_eq!(e.server_subjects("Papierkorb"), ["Nachricht 2"]);
    assert_eq!(e.local_count("INBOX"), 2);
    assert_eq!(e.local_count("Papierkorb"), 1);
}

#[tokio::test]
async fn abgelehnter_auftrag_verfaellt_nachricht_kommt_zurueck() {
    let e = env(true).await;
    let id = e.message("INBOX", 1);
    e.vormerken("INBOX", &[id], false).unwrap();
    // Die UID ist vorgemerkt; der Abgleich lädt sie nicht neu, solange der
    // Auftrag besteht (z. B. nach einem Netzfehler beim Senden).
    let inbox = e.folder("INBOX");
    let uids = e
        .db()
        .run(|c| remove::pending_uids(c, &e.account, inbox))
        .unwrap();
    assert_eq!(uids.len(), 1);
    // Server ohne MOVE und UIDPLUS: Senden schlägt fehl, Auftrag verfällt,
    // die Nachricht kommt beim nächsten Abgleich zurück.
    {
        let mut st = e.store.lock().unwrap();
        st.no_move = true;
        st.no_uidplus = true;
    }
    assert!(matches!(e.try_sync().await, Err(Error::DeleteUnsupported)));
    assert_eq!(e.pending(), 0);
    assert_eq!(e.server_subjects("INBOX").len(), 3);
    e.sync().await;
    assert_eq!(e.local_count("INBOX"), 3);
}

#[tokio::test]
async fn neue_uidvalidity_verwirft_auftrag() {
    let e = env(true).await;
    let id = e.message("INBOX", 3);
    e.vormerken("INBOX", &[id], false).unwrap();
    e.store.lock().unwrap().renumber("INBOX");
    let writes = e.store.lock().unwrap().write_commands;
    // Lokal ist die alte UIDVALIDITY gespeichert, also wird gesendet und der
    // Server meldet die neue: nichts gelöscht, Auftrag verworfen.
    assert!(e.try_sync().await.is_err());
    assert_eq!(e.store.lock().unwrap().write_commands, writes);
    assert_eq!(e.pending(), 0);
    assert_eq!(e.server_subjects("INBOX").len(), 3);
    e.sync().await;
    assert_eq!(e.local_count("INBOX"), 3);
}

#[tokio::test]
async fn endgueltig_nur_nach_bestaetigung() {
    let e = env(true).await;
    let id = e.message("INBOX", 1);
    e.vormerken("INBOX", &[id], false).unwrap();
    e.sync().await;
    let im_papierkorb = e.message("Papierkorb", 1);
    assert!(matches!(
        e.vormerken("Papierkorb", &[im_papierkorb], false),
        Err(Error::ConfirmPermanentDelete)
    ));
    assert_eq!(e.pending(), 0);
    assert_eq!(
        e.vormerken("Papierkorb", &[im_papierkorb], true).unwrap(),
        Outcome::Deleted(1)
    );
    e.sync().await;
    assert!(e.server_subjects("Papierkorb").is_empty());
    assert_eq!(e.store.lock().unwrap().plain_expunges, 0);
    assert_eq!(e.local_count("Papierkorb"), 0);
}
