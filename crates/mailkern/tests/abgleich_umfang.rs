//! Feature 35: Umfang des Mail-Abgleichs je Konto („letzte n Monate“ oder
//! alle). Erster Abgleich lädt nur ab dem Stichtag, Folge-Abgleiche nur
//! Neues; Wechsel auf „alle“ lädt ältere nach. Negativfälle: ungültige
//! Monate, unbekanntes Konto. Nur synthetische Konten und Nachrichten.

use std::sync::Arc;

use mailkern::account::{self, NewAccount, Security, Server};
use mailkern::store::{self, Db, VaultDb};
use mailkern::tls::Trust;
use mailkern::{Error, imap, sync};
use testserver::imap::{Config, ImapServer, Misbehavior, Mode, Shared};
use testserver::{HOST, TestCa, random_secret};
use tresor::{KdfParams, Vault};

fn mail(subject: &str, date: &str) -> Vec<u8> {
    format!(
        "Date: {date}\r\nFrom: bob@example.org\r\nTo: alice@example.org\r\nSubject: {subject}\r\nMessage-ID: <{subject}@example.org>\r\n\r\nText\r\n"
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
    let ca = TestCa::new("Test-CA Abgleich-Umfang");
    let store: Shared = Default::default();
    {
        let mut st = store.lock().unwrap();
        st.honor_since = true;
        st.add("INBOX", &mail("Alt", "Mon, 2 Mar 2026 10:00:00 +0000"), &[]);
        st.add(
            "INBOX",
            &mail("Mittel", "Thu, 1 Oct 2026 10:00:00 +0000"),
            &[],
        );
        st.add("INBOX", &mail("Neu", "Fri, 4 Dec 2026 10:00:00 +0000"), &[]);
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
    Env {
        _tmp: tmp,
        vault,
        ca,
        user,
        password,
        store,
        server,
        account,
    }
}

impl Env {
    fn db(&self) -> VaultDb {
        VaultDb::new(self.vault.clone()).unwrap()
    }
    async fn sync(&self) {
        let mut s = imap::connect(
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
        .unwrap();
        sync::sync_account(&mut s, &self.account, &self.db())
            .await
            .unwrap();
        let _ = s.logout().await;
    }
    fn subjects(&self) -> Vec<String> {
        let inbox = self
            .db()
            .run(|c| store::local_folders(c, &self.account))
            .unwrap()
            .into_iter()
            .find(|f| f.name == "INBOX")
            .unwrap()
            .id;
        let mut v: Vec<String> = self
            .db()
            .run(|c| store::list_messages(c, &self.account, inbox, 0, 100))
            .unwrap()
            .into_iter()
            .map(|m| m.subject)
            .collect();
        v.sort();
        v
    }
}

/// 2026-12-07 00:00 UTC.
const HEUTE: i64 = 1_796_601_600;

#[tokio::test]
async fn nur_ab_stichtag_dann_neues_dann_alles() {
    let e = env().await;
    // „Letzte 3 Monate“: Stichtag 7. September 2026.
    let since = account::since_months(HEUTE, 3).unwrap();
    assert_eq!(since, 1_788_739_200);
    e.db()
        .run(|c| account::set_sync_since(c, &e.account, Some(since)))
        .unwrap();
    assert_eq!(
        e.db().run(|c| account::sync_since(c, &e.account)).unwrap(),
        Some(since)
    );
    e.sync().await;
    assert_eq!(e.subjects(), ["Mittel", "Neu"]);
    assert!(
        e.store
            .lock()
            .unwrap()
            .searches
            .iter()
            .any(|s| s == "SINCE 7-Sep-2026")
    );

    // Neue Nachricht kommt, die alte bleibt draußen.
    e.store.lock().unwrap().add(
        "INBOX",
        &mail("Neuer", "Sun, 6 Dec 2026 08:00:00 +0000"),
        &[],
    );
    e.sync().await;
    assert_eq!(e.subjects(), ["Mittel", "Neu", "Neuer"]);

    // Wechsel auf „alle“: ältere werden nachgeladen.
    e.db()
        .run(|c| account::set_sync_since(c, &e.account, None))
        .unwrap();
    e.sync().await;
    assert_eq!(e.subjects(), ["Alt", "Mittel", "Neu", "Neuer"]);
}

#[tokio::test]
async fn standard_alle_und_ungueltige_werte() {
    let e = env().await;
    assert_eq!(
        e.db().run(|c| account::sync_since(c, &e.account)).unwrap(),
        None
    );
    e.sync().await;
    assert_eq!(e.subjects(), ["Alt", "Mittel", "Neu"]);
    for m in [0, 121, 10_000] {
        assert!(
            matches!(account::since_months(HEUTE, m), Err(Error::InvalidInput(_))),
            "{m}"
        );
    }
    assert!(
        e.db()
            .run(|c| account::set_sync_since(c, &e.account, Some(-1)))
            .is_err()
    );
    assert!(matches!(
        e.db()
            .run(|c| account::set_sync_since(c, "unbekannt", None)),
        Err(Error::AccountNotFound)
    ));
    // Monatsende: 31. März minus 1 Monat → 28. Februar.
    let maerz31 = 1_774_915_200; // 2026-03-31 00:00 UTC
    assert_eq!(account::since_months(maerz31, 1).unwrap(), 1_772_236_800);
}
