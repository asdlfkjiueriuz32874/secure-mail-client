//! Labels (IMAP-Schlüsselwörter): setzen, entfernen, Abgleich, Suche lokal
//! und am Server, Umbenennen, Server ohne eigene Schlüsselwörter.
//! Nur synthetische Konten und Nachrichten.

use std::sync::Arc;

use mailkern::account::{self, NewAccount, Security, Server};
use mailkern::search::{self, Scope};
use mailkern::store::{self, Db, VaultDb};
use mailkern::tls::Trust;
use mailkern::{Error, actions, imap, labels, sync};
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
    let ca = TestCa::new("Test-CA Labels");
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
    fn inbox_msg(&self) -> (i64, i64) {
        let inbox = self.folder_id("INBOX");
        let m = self
            .db()
            .run(|c| store::list_messages(c, &self.account, inbox, 0, 50))
            .unwrap()[0]
            .id;
        (inbox, m)
    }
    async fn label(&self, keyword: &str, on: bool) -> mailkern::Result<usize> {
        let (inbox, m) = self.inbox_msg();
        let mut s = self.session().await;
        let r = labels::set(&self.db(), &mut s, &self.account, inbox, &[m], keyword, on).await;
        let _ = s.logout().await;
        r
    }
    fn server_flags(&self) -> Vec<String> {
        let mut st = self.store.lock().unwrap();
        st.mailbox("INBOX").messages[0].flags.clone()
    }
    fn local_labels(&self) -> Vec<String> {
        let inbox = self.folder_id("INBOX");
        self.db()
            .run(|c| store::list_messages(c, &self.account, inbox, 0, 50))
            .unwrap()[0]
            .labels
            .clone()
    }
    fn hits(&self, q: &str) -> usize {
        self.db()
            .run(|c| search::search(c, q, &Scope::default()))
            .unwrap()
            .len()
    }
}

#[tokio::test]
async fn label_setzen_suchen_entfernen() {
    let e = env().await;
    let l = e.db().run(|c| labels::create(c, "Kunde Müller")).unwrap();
    assert_eq!(l.keyword, "Kunde_M&APw-ller");
    assert_eq!(e.label(&l.keyword, true).await.unwrap(), 1);
    assert!(e.server_flags().contains(&l.keyword));
    assert_eq!(e.local_labels(), vec![l.keyword.clone()]);
    // Abgleich behält das Schlüsselwort.
    e.sync().await;
    assert_eq!(e.local_labels(), vec![l.keyword.clone()]);
    // Lokale Suche nach Label (Name, auch anders geschrieben).
    e.db().run(|c| search::index_pending(c, 100)).unwrap();
    assert_eq!(e.hits("label:\"Kunde Müller\""), 1);
    assert_eq!(e.hits("label:\"kunde müller\" Projekt"), 1);
    assert_eq!(e.hits("label:Anderes"), 0);
    // Umbenennen: Schlüsselwort bleibt, Suche mit neuem Namen.
    e.db()
        .run(|c| labels::rename(c, &l.keyword, "Kunde M."))
        .unwrap();
    assert_eq!(e.hits("label:\"Kunde M.\""), 1);
    // Server-Suche: KEYWORD-Kriterium.
    let mut q = search::parse("label:\"Kunde M.\"").unwrap();
    e.db().run(|c| search::resolve_labels(c, &mut q)).unwrap();
    assert_eq!(
        search::imap_criteria(&q).unwrap(),
        "KEYWORD Kunde_M&APw-ller"
    );
    // Entfernen.
    e.label(&l.keyword, false).await.unwrap();
    assert!(!e.server_flags().contains(&l.keyword));
    assert!(e.local_labels().is_empty());
    assert_eq!(e.hits("label:\"Kunde M.\""), 0);
}

#[tokio::test]
async fn server_ohne_eigene_schluesselwoerter() {
    let e = env().await;
    e.store.lock().unwrap().no_keywords = true;
    let l = e.db().run(|c| labels::create(c, "Wichtig")).unwrap();
    let r = e.label(&l.keyword, true).await;
    assert!(matches!(r, Err(Error::InvalidInput(_))), "{r:?}");
    assert!(e.local_labels().is_empty());
}

/// Regressionstest (Issue #73): Ohne Markierungs-Echo auf STORE gilt das
/// Label trotzdem, wenn der Server es gespeichert hat.
#[tokio::test]
async fn label_und_markierung_ohne_store_antwort() {
    let e = env().await;
    e.store.lock().unwrap().quiet_store = true;
    let l = e.db().run(|c| labels::create(c, "Wichtig")).unwrap();
    e.label(&l.keyword, true).await.unwrap();
    assert!(e.server_flags().contains(&l.keyword));
    assert_eq!(e.local_labels(), vec!["Wichtig".to_owned()]);
    e.label(&l.keyword, false).await.unwrap();
    assert!(!e.server_flags().contains(&l.keyword));
    let (inbox, m) = e.inbox_msg();
    let mut s = e.session().await;
    let n = actions::set_flag(
        &e.db(),
        &mut s,
        &e.account,
        inbox,
        &[m],
        actions::Flag::Seen,
        true,
    )
    .await
    .unwrap();
    // Nochmals: Flag schon gesetzt, Server ändert und meldet nichts.
    actions::set_flag(
        &e.db(),
        &mut s,
        &e.account,
        inbox,
        &[m],
        actions::Flag::Seen,
        true,
    )
    .await
    .unwrap();
    let _ = s.logout().await;
    assert_eq!(n, 1);
    assert!(e.server_flags().contains(&"\\Seen".to_owned()));
}

#[tokio::test]
async fn ungueltige_labels_und_systemschluesselwoerter() {
    let e = env().await;
    for bad in ["\\Seen", "$Junk", "a(b", "x y", ""] {
        assert!(
            matches!(e.label(bad, true).await, Err(Error::InvalidInput(_))),
            "{bad:?}"
        );
    }
    assert!(
        e.server_flags()
            .iter()
            .all(|f| f.starts_with('\\') || f.is_empty())
    );
    // Fremde System-Schlüsselwörter vom Server erscheinen nicht als Label.
    e.store.lock().unwrap().mailbox("INBOX").messages[0]
        .flags
        .extend([
            "$Forwarded".to_owned(),
            "NonJunk".to_owned(),
            "Privat".to_owned(),
        ]);
    e.sync().await;
    assert_eq!(e.local_labels(), vec!["Privat".to_owned()]);
    // Doppelte Namen, Grenzen.
    e.db().run(|c| labels::create(c, "Wichtig")).unwrap();
    assert!(e.db().run(|c| labels::create(c, "wichtig")).is_err());
    assert!(search::parse("label:a label:b label:c label:d").is_err());
}

/// Regressionstest: Ein `NO` auf STORE darf lokal nichts ändern (vorher
/// galt die Markierung lokal trotzdem als gesetzt).
#[tokio::test]
async fn markierung_bei_no_bleibt_lokal_unveraendert() {
    let e = env().await;
    e.store.lock().unwrap().store_fails = true;
    let (inbox, m) = e.inbox_msg();
    let mut s = e.session().await;
    let r = actions::set_flag(
        &e.db(),
        &mut s,
        &e.account,
        inbox,
        &[m],
        actions::Flag::Flagged,
        true,
    )
    .await;
    let _ = s.logout().await;
    assert!(matches!(r, Err(Error::InvalidInput(_))), "{r:?}");
    let row = e
        .db()
        .run(|c| store::list_messages(c, &e.account, inbox, 0, 50))
        .unwrap()
        .remove(0);
    assert!(!row.flagged);
}
