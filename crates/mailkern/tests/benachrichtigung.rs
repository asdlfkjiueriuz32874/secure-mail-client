//! Neue Mails erkennen: IMAP IDLE und STATUS-Abfrage gegen den
//! nachgestellten Server; neue Nachrichten nach einem Abgleich. Nur
//! synthetische Daten.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use mailkern::account::{self, NewAccount, Security, Server};
use mailkern::store::{self, Db, VaultDb};
use mailkern::tls::Trust;
use mailkern::watch::{self, Target};
use mailkern::{Error, imap, sync};
use testserver::imap::{Config, ImapServer, Misbehavior, Mode, Shared};
use testserver::{HOST, TestCa, random_secret};
use tresor::{KdfParams, Vault};

fn mail(nr: u32) -> Vec<u8> {
    format!(
        "From: Absender {nr} <absender{nr}@example.org>\r\nTo: alice@example.org\r\nSubject: Betreff {nr}\r\nDate: Wed, 02 Dec 2026 10:0{}:00 +0000\r\nMessage-ID: <n{nr}@example.org>\r\n\r\nText {nr}\r\n",
        nr % 10
    )
    .into_bytes()
}

struct Env {
    _tmp: tempfile::TempDir,
    vault: Arc<Vault>,
    ca: TestCa,
    password: String,
    store: Shared,
    server: ImapServer,
}

const USER: &str = "alice@example.org";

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
    let ca = TestCa::new("Test-CA Benachrichtigung");
    let store: Shared = Default::default();
    store.lock().unwrap().add("INBOX", &mail(1), &["\\Seen"]);
    let password = random_secret();
    let server = ImapServer::start(Config {
        mode: Mode::ImplicitTls,
        tls: ca.server_config(&[HOST]),
        user: USER.into(),
        password: password.clone(),
        misbehavior: Misbehavior::None,
        store: store.clone(),
    })
    .await;
    Env {
        _tmp: tmp,
        vault,
        ca,
        password,
        store,
        server,
    }
}

impl Env {
    fn trust(&self) -> Trust {
        Trust::Roots(vec![self.ca.root()])
    }
    fn target(&self) -> Target {
        Target {
            account_id: "a1".into(),
            name: "Privat".into(),
            imap: Server {
                host: HOST.into(),
                port: self.server.port(),
                security: Security::Tls,
            },
            username: USER.into(),
            inbox: "INBOX".into(),
        }
    }
    fn db(&self) -> VaultDb {
        VaultDb::new(self.vault.clone()).unwrap()
    }
    fn account(&self) -> String {
        let n = NewAccount {
            name: "Privat".into(),
            email: USER.into(),
            username: USER.into(),
            imap: Server {
                host: "imap.example.org".into(),
                port: 993,
                security: Security::Tls,
            },
            smtp: Server {
                host: "smtp.example.org".into(),
                port: 465,
                security: Security::Tls,
            },
        };
        self.db().run(|c| account::create(c, n)).unwrap().id
    }
    async fn sync(&self, account: &str) {
        let mut s = imap::connect(&self.target().imap, USER, &self.password, &self.trust())
            .await
            .unwrap();
        sync::sync_account(&mut s, account, &self.db())
            .await
            .unwrap();
        let _ = s.logout().await;
    }
}

async fn until(what: impl Fn() -> bool) {
    let t = Instant::now();
    while !what() {
        assert!(t.elapsed() < Duration::from_secs(5), "Zeitüberschreitung");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Startet die Überwachung im Hintergrund; gibt Zähler, Stopp und Handle zurück.
fn start(
    e: &Env,
    poll: Duration,
) -> (
    Arc<AtomicUsize>,
    tokio::sync::watch::Sender<bool>,
    tokio::task::JoinHandle<mailkern::Result<()>>,
) {
    let count = Arc::new(AtomicUsize::new(0));
    let (tx, rx) = tokio::sync::watch::channel(false);
    let (t, pw, trust, c) = (e.target(), e.password.clone(), e.trust(), count.clone());
    let h = tokio::spawn(async move {
        watch::watch_inbox(
            &t,
            &pw,
            &trust,
            poll,
            || {
                c.fetch_add(1, Ordering::SeqCst);
            },
            rx,
        )
        .await
    });
    (count, tx, h)
}

#[tokio::test]
async fn idle_meldet_neue_nachricht_sofort() {
    let e = env().await;
    let (count, stop, h) = start(&e, Duration::from_secs(3600));
    until(|| e.store.lock().unwrap().idles >= 1).await;
    e.store.lock().unwrap().add("INBOX", &mail(2), &[]);
    until(|| count.load(Ordering::SeqCst) == 1).await;
    e.store.lock().unwrap().add("INBOX", &mail(3), &[]);
    until(|| count.load(Ordering::SeqCst) == 2).await;
    // Nur lesend: keine Inhalte geladen, nichts verändert.
    {
        let st = e.store.lock().unwrap();
        assert_eq!(st.body_fetches, 0);
        assert_eq!(st.write_commands, 0);
    }
    stop.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(5), h)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

/// Regression (CI, Etappe 16/17): Eine Nachricht, die zwischen DONE und dem
/// nächsten IDLE eintrifft und vom Server mit der Antwort auf DONE gemeldet
/// wird, darf nicht verloren gehen.
#[tokio::test]
async fn idle_meldung_zwischen_done_und_idle_geht_nicht_verloren() {
    let e = env().await;
    let (count, stop, h) = start(&e, Duration::from_secs(3600));
    until(|| e.store.lock().unwrap().idles >= 1).await;
    e.store.lock().unwrap().arrive_on_done.push(mail(3));
    e.store.lock().unwrap().add("INBOX", &mail(2), &[]);
    until(|| count.load(Ordering::SeqCst) == 2).await;
    assert!(e.store.lock().unwrap().arrive_on_done.is_empty());
    stop.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(5), h)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn ohne_idle_regelmaessige_abfrage() {
    let e = env().await;
    e.store.lock().unwrap().no_idle = true;
    let (count, stop, h) = start(&e, Duration::from_millis(100));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(count.load(Ordering::SeqCst), 0);
    e.store.lock().unwrap().add("INBOX", &mail(2), &[]);
    until(|| count.load(Ordering::SeqCst) == 1).await;
    assert_eq!(e.store.lock().unwrap().idles, 0);
    stop.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(5), h)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn falsches_passwort_und_fremde_ca() {
    let e = env().await;
    let (_tx, rx) = tokio::sync::watch::channel(false);
    // Falsches Passwort zur Laufzeit erzeugt (keine festen Testpasswörter).
    let falsch = random_secret();
    let r = watch::watch_inbox(
        &e.target(),
        &falsch,
        &e.trust(),
        watch::POLL,
        || {},
        rx.clone(),
    )
    .await;
    assert!(matches!(r, Err(Error::LoginRejected)));
    let andere = TestCa::new("Andere CA");
    let r = watch::watch_inbox(
        &e.target(),
        &e.password,
        &Trust::Roots(vec![andere.root()]),
        watch::POLL,
        || {},
        rx,
    )
    .await;
    assert!(matches!(r, Err(Error::Certificate)));
}

#[tokio::test]
async fn neue_nachrichten_nach_abgleich() {
    let e = env().await;
    let acc = e.account();
    // Vor dem ersten Abgleich: nichts zu melden.
    assert_eq!(e.db().run(|c| store::inbox_mark(c, &acc)).unwrap(), None);
    e.sync(&acc).await;
    let mark = e.db().run(|c| store::inbox_mark(c, &acc)).unwrap().unwrap();
    assert!(mark > 0);
    // Zwei neue, davon eine bereits gelesen (z. B. auf dem Telefon).
    {
        let mut st = e.store.lock().unwrap();
        st.add("INBOX", &mail(2), &[]);
        st.add("INBOX", &mail(3), &["\\Seen"]);
    }
    e.sync(&acc).await;
    let (n, list) = e
        .db()
        .run(|c| store::new_inbox_messages(c, &acc, mark, 5))
        .unwrap();
    assert_eq!(n, 1);
    assert_eq!(list[0].1, "Betreff 2");
    assert!(list[0].0.contains("absender2@example.org"));
    assert_eq!(
        e.db()
            .run(|c| store::inbox_name(c, &acc))
            .unwrap()
            .as_deref(),
        Some("INBOX")
    );
}

fn id_of(e: &Env, acc: &str, subject: &str) -> i64 {
    e.db()
        .run(|c| {
            Ok(c.query_row(
                "SELECT id FROM messages WHERE account_id = ?1 AND subject = ?2",
                rusqlite::params![acc, subject],
                |r| r.get(0),
            )?)
        })
        .unwrap()
}

fn local_flags(e: &Env, id: i64) -> (String, i64) {
    e.db()
        .run(|c| {
            Ok(c.query_row(
                "SELECT flags, seen_pending FROM messages WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?)
        })
        .unwrap()
}

#[tokio::test]
async fn gelesen_lokal_sofort_und_beim_abgleich_an_den_server() {
    let e = env().await;
    let acc = e.account();
    e.store.lock().unwrap().add("INBOX", &mail(2), &[]);
    e.sync(&acc).await;
    let id = id_of(&e, &acc, "Betreff 2");
    assert!(e.db().run(|c| store::mark_seen(c, &acc, id)).unwrap());
    // Zweites Mal: nichts zu tun. Fremdes Konto: abgewiesen.
    assert!(!e.db().run(|c| store::mark_seen(c, &acc, id)).unwrap());
    assert!(e.db().run(|c| store::mark_seen(c, "fremd", id)).is_err());
    let (flags, pending) = local_flags(&e, id);
    assert!(flags.contains("\\Seen"));
    assert_eq!(pending, 1);
    // Abgleich: zuerst an den Server, Server-Markierungen überschreiben nicht.
    let mut s = imap::connect(&e.target().imap, USER, &e.password, &e.trust())
        .await
        .unwrap();
    let r = sync::sync_account(&mut s, &acc, &e.db()).await.unwrap();
    let _ = s.logout().await;
    assert_eq!(r.flags_sent, 1);
    let (flags, pending) = local_flags(&e, id);
    assert!(flags.contains("\\Seen"));
    assert_eq!(pending, 0);
    let st = e.store.lock().unwrap();
    let m = st.mailboxes[0]
        .messages
        .iter()
        .find(|m| m.uid == 2)
        .unwrap();
    assert!(m.flags.iter().any(|f| f == "\\Seen"));
}

#[tokio::test]
async fn gelesen_verfaellt_bei_neuer_uidvalidity() {
    let e = env().await;
    let acc = e.account();
    e.store.lock().unwrap().add("INBOX", &mail(2), &[]);
    e.sync(&acc).await;
    let id = id_of(&e, &acc, "Betreff 2");
    e.db().run(|c| store::mark_seen(c, &acc, id)).unwrap();
    e.store.lock().unwrap().renumber("INBOX");
    e.sync(&acc).await;
    // Keine Markierung auf eine womöglich andere Nachricht übertragen.
    let st = e.store.lock().unwrap();
    assert!(
        st.mailboxes[0]
            .messages
            .iter()
            .all(|m| m.uid == 1 || !m.flags.iter().any(|f| f == "\\Seen"))
    );
}
