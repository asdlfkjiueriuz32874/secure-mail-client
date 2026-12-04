//! Nachrichten löschen: Papierkorb, endgültig nur nach Bestätigung, kein
//! einfaches EXPUNGE, UIDVALIDITY, Kontotrennung, Sperre. Nur synthetische Daten.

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
    let ca = TestCa::new("Test-CA Löschen");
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
        let mut s = self.session().await;
        sync::sync_account(&mut s, &self.account, &self.db())
            .await
            .unwrap();
        let _ = s.logout().await;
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

    async fn loeschen(
        &self,
        folder: &str,
        ids: &[i64],
        endgueltig: bool,
    ) -> mailkern::Result<Outcome> {
        let f = self.folder(folder);
        let plan = self
            .db()
            .run(|c| remove::plan(c, &self.account, f, ids, endgueltig))?;
        let mut s = self.session().await;
        let r = remove::execute(&self.db(), &mut s, &self.account, &plan).await;
        let _ = s.logout().await;
        r
    }
}

#[tokio::test]
async fn in_den_papierkorb_mit_move() {
    let e = env(true).await;
    let id = e.message("INBOX", 2);
    let r = e.loeschen("INBOX", &[id], false).await.unwrap();
    assert_eq!(r, Outcome::MovedToTrash(1));
    assert_eq!(
        e.server_subjects("INBOX"),
        vec!["Nachricht 1", "Nachricht 3"]
    );
    assert_eq!(e.server_subjects("Papierkorb"), vec!["Nachricht 2"]);
    assert_eq!(e.local_count("INBOX"), 2);
    e.sync().await;
    assert_eq!(e.local_count("Papierkorb"), 1);
    assert_eq!(e.store.lock().unwrap().plain_expunges, 0);
}

#[tokio::test]
async fn ohne_move_kopieren_und_nur_eigene_uids_entfernen() {
    let e = env(true).await;
    {
        let mut st = e.store.lock().unwrap();
        st.no_move = true;
        // Ein anderes Programm hat Nachricht 3 als gelöscht markiert.
        st.mailbox("INBOX").messages[2]
            .flags
            .push("\\Deleted".into());
    }
    let id = e.message("INBOX", 1);
    let r = e.loeschen("INBOX", &[id], false).await.unwrap();
    assert_eq!(r, Outcome::MovedToTrash(1));
    assert_eq!(e.server_subjects("Papierkorb"), vec!["Nachricht 1"]);
    // Nachricht 3 bleibt: es wurde nur die eigene UID entfernt (UID EXPUNGE).
    assert_eq!(
        e.server_subjects("INBOX"),
        vec!["Nachricht 2", "Nachricht 3"]
    );
    assert_eq!(e.store.lock().unwrap().plain_expunges, 0);
}

#[tokio::test]
async fn im_papierkorb_nur_nach_bestaetigung_endgueltig() {
    let e = env(true).await;
    let id = e.message("INBOX", 1);
    e.loeschen("INBOX", &[id], false).await.unwrap();
    e.sync().await;
    let im_korb = e.message("Papierkorb", 1);
    let r = e.loeschen("Papierkorb", &[im_korb], false).await;
    assert!(matches!(r, Err(Error::ConfirmPermanentDelete)));
    assert_eq!(e.server_subjects("Papierkorb").len(), 1, "unverändert");
    let r = e.loeschen("Papierkorb", &[im_korb], true).await.unwrap();
    assert_eq!(r, Outcome::Deleted(1));
    assert!(e.server_subjects("Papierkorb").is_empty());
    assert_eq!(e.local_count("Papierkorb"), 0);
}

#[tokio::test]
async fn ohne_papierkorb_nur_nach_bestaetigung() {
    let e = env(false).await;
    let id = e.message("INBOX", 2);
    assert!(matches!(
        e.loeschen("INBOX", &[id], false).await,
        Err(Error::ConfirmPermanentDelete)
    ));
    assert_eq!(e.server_subjects("INBOX").len(), 3);
    assert_eq!(
        e.loeschen("INBOX", &[id], true).await.unwrap(),
        Outcome::Deleted(1)
    );
    assert_eq!(
        e.server_subjects("INBOX"),
        vec!["Nachricht 1", "Nachricht 3"]
    );
}

#[tokio::test]
async fn ohne_move_und_uidplus_wird_nichts_geloescht() {
    let e = env(true).await;
    {
        let mut st = e.store.lock().unwrap();
        st.no_move = true;
        st.no_uidplus = true;
    }
    let vorher = e.store.lock().unwrap().write_commands;
    let id = e.message("INBOX", 1);
    assert!(matches!(
        e.loeschen("INBOX", &[id], false).await,
        Err(Error::DeleteUnsupported)
    ));
    assert_eq!(e.store.lock().unwrap().write_commands, vorher);
    assert_eq!(e.server_subjects("INBOX").len(), 3);
    assert_eq!(e.local_count("INBOX"), 3);
}

#[tokio::test]
async fn geaenderte_uidvalidity_loescht_nichts() {
    let e = env(true).await;
    let id = e.message("INBOX", 1);
    let f = e.folder("INBOX");
    let plan = e
        .db()
        .run(|c| remove::plan(c, &e.account, f, &[id], false))
        .unwrap();
    // Postfach wurde auf dem Server neu angelegt; UID 1 ist jetzt eine andere Nachricht.
    e.store.lock().unwrap().renumber("INBOX");
    let mut s = e.session().await;
    let r = remove::execute(&e.db(), &mut s, &e.account, &plan).await;
    assert!(matches!(r, Err(Error::UidValidityChanged)));
    assert_eq!(e.server_subjects("INBOX").len(), 3);
    assert!(e.server_subjects("Papierkorb").is_empty());
}

#[tokio::test]
async fn kontotrennung_und_fremde_ordner() {
    let e = env(true).await;
    let id = e.message("INBOX", 1);
    let f = e.folder("INBOX");
    let anderes = e
        .db()
        .run(|c| {
            let s = |h: &str| Server {
                host: h.into(),
                port: 993,
                security: Security::Tls,
            };
            account::create(
                c,
                NewAccount {
                    name: "Bob".into(),
                    email: "bob@example.org".into(),
                    username: "bob@example.org".into(),
                    imap: s("imap.example.org"),
                    smtp: s("smtp.example.org"),
                },
            )
        })
        .unwrap()
        .id;
    assert!(matches!(
        e.db().run(|c| remove::plan(c, &anderes, f, &[id], true)),
        Err(Error::NotFound)
    ));
    // Nachricht aus einem anderen Ordner desselben Kontos.
    let korb = e.folder("Papierkorb");
    assert!(matches!(
        e.db()
            .run(|c| remove::plan(c, &e.account, korb, &[id], true)),
        Err(Error::NotFound)
    ));
    assert!(
        e.db()
            .run(|c| remove::plan(c, &e.account, f, &[], true))
            .is_err()
    );
}

#[tokio::test]
async fn gesperrt_veraendert_nichts_auf_dem_server() {
    let e = env(true).await;
    let id = e.message("INBOX", 1);
    let f = e.folder("INBOX");
    let db = e.db();
    let plan = db
        .run(|c| remove::plan(c, &e.account, f, &[id], false))
        .unwrap();
    let mut s = e.session().await;
    let vorher = e.store.lock().unwrap().write_commands;
    e.vault.lock();
    assert!(
        remove::execute(&db, &mut s, &e.account, &plan)
            .await
            .is_err()
    );
    assert_eq!(e.store.lock().unwrap().write_commands, vorher);
    assert_eq!(e.server_subjects("INBOX").len(), 3);
}

// ------------------------------- Verschieben, Archivieren, Markieren (Etappe 15)

use mailkern::actions::{self, Flag};

#[tokio::test]
async fn verschieben_und_archivieren() {
    let e = env(true).await;
    e.store.lock().unwrap().create("Archiv", &["\\Archive"]);
    e.store.lock().unwrap().create("Projekte", &[]);
    e.sync().await;
    let inbox = e.folder("INBOX");
    let id = e.message("INBOX", 1);
    // Verschieben in einen beliebigen Ordner.
    let projekte = e.folder("Projekte");
    let plan = e
        .db()
        .run(|c| actions::move_plan(c, &e.account, inbox, &[id], projekte))
        .unwrap();
    let mut s = e.session().await;
    assert_eq!(
        actions::execute_move(&e.db(), &mut s, &e.account, &plan)
            .await
            .unwrap(),
        1
    );
    assert_eq!(e.server_subjects("Projekte"), vec!["Nachricht 1"]);
    assert_eq!(e.local_count("INBOX"), 2);
    // Archivieren: Archivordner des Kontos.
    let arch = e
        .db()
        .run(|c| actions::archive_folder(c, &e.account))
        .unwrap()
        .unwrap();
    assert_eq!(arch, e.folder("Archiv"));
    let id2 = e.message("INBOX", 2);
    let plan = e
        .db()
        .run(|c| actions::move_plan(c, &e.account, inbox, &[id2], arch))
        .unwrap();
    actions::execute_move(&e.db(), &mut s, &e.account, &plan)
        .await
        .unwrap();
    assert_eq!(e.server_subjects("Archiv"), vec!["Nachricht 2"]);
    // Gleicher Ordner und fremde Ordner: abgelehnt.
    let id3 = e.message("INBOX", 3);
    assert!(matches!(
        e.db()
            .run(|c| actions::move_plan(c, &e.account, inbox, &[id3], inbox)),
        Err(mailkern::Error::InvalidInput(_))
    ));
    assert!(matches!(
        e.db()
            .run(|c| actions::move_plan(c, &e.account, inbox, &[id3], 99_999)),
        Err(mailkern::Error::NotFound)
    ));
    let _ = s.logout().await;
}

#[tokio::test]
async fn ohne_archivordner_keiner() {
    let e = env(true).await;
    assert_eq!(
        e.db()
            .run(|c| actions::archive_folder(c, &e.account))
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn fahne_und_ungelesen() {
    let e = env(true).await;
    let inbox = e.folder("INBOX");
    let id = e.message("INBOX", 1);
    let mut s = e.session().await;
    actions::set_flag(
        &e.db(),
        &mut s,
        &e.account,
        inbox,
        &[id],
        Flag::Flagged,
        true,
    )
    .await
    .unwrap();
    actions::set_flag(&e.db(), &mut s, &e.account, inbox, &[id], Flag::Seen, true)
        .await
        .unwrap();
    {
        let mut st = e.store.lock().unwrap();
        let m = st
            .mailbox("INBOX")
            .messages
            .iter()
            .find(|m| m.uid == 1)
            .unwrap()
            .clone();
        assert!(
            m.flags.contains(&"\\Flagged".to_owned()) && m.flags.contains(&"\\Seen".to_owned())
        );
    }
    let row = |e: &Env| {
        e.db()
            .run(|c| store::list_messages(c, &e.account, inbox, 0, 10))
            .unwrap()
            .into_iter()
            .find(|m| m.id == id)
            .unwrap()
    };
    assert!(row(&e).flagged && row(&e).seen);
    // Als ungelesen: auch eine vorgemerkte Gelesen-Markierung verfällt.
    e.db().run(|c| store::mark_seen(c, &e.account, id)).unwrap();
    actions::set_flag(&e.db(), &mut s, &e.account, inbox, &[id], Flag::Seen, false)
        .await
        .unwrap();
    assert!(!row(&e).seen);
    let (_, pend) = e
        .db()
        .run(|c| store::pending_seen(c, &e.account, inbox))
        .unwrap();
    assert!(pend.is_empty(), "keine nachträgliche Gelesen-Markierung");
    {
        let mut st = e.store.lock().unwrap();
        let m = st
            .mailbox("INBOX")
            .messages
            .iter()
            .find(|m| m.uid == 1)
            .unwrap()
            .clone();
        assert!(!m.flags.contains(&"\\Seen".to_owned()));
    }
    let _ = s.logout().await;
}

#[tokio::test]
async fn markieren_bei_neuer_uidvalidity_nichts() {
    let e = env(true).await;
    let inbox = e.folder("INBOX");
    let id = e.message("INBOX", 1);
    e.store.lock().unwrap().renumber("INBOX");
    let mut s = e.session().await;
    let r = actions::set_flag(
        &e.db(),
        &mut s,
        &e.account,
        inbox,
        &[id],
        Flag::Flagged,
        true,
    )
    .await;
    assert!(matches!(r, Err(mailkern::Error::UidValidityChanged)));
    assert!(
        e.store
            .lock()
            .unwrap()
            .mailbox("INBOX")
            .messages
            .iter()
            .all(|m| m.flags.is_empty())
    );
}

#[test]
fn signatur_pruefen() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let e = rt.block_on(env(true));
    let db = e.db();
    assert_eq!(
        db.run(|c| mailkern::account::signature(c, &e.account))
            .unwrap(),
        ""
    );
    db.run(|c| mailkern::account::set_signature(c, &e.account, "Alice Beispiel\r\nTel. 0000  \n"))
        .unwrap();
    assert_eq!(
        db.run(|c| mailkern::account::signature(c, &e.account))
            .unwrap(),
        "Alice Beispiel\nTel. 0000"
    );
    assert!(
        db.run(|c| mailkern::account::set_signature(c, &e.account, "a\u{7}b"))
            .is_err()
    );
    assert!(
        db.run(|c| mailkern::account::set_signature(c, &e.account, &"x".repeat(4001)))
            .is_err()
    );
    assert!(
        db.run(|c| mailkern::account::set_signature(c, "fremd", "x"))
            .is_err()
    );
}
