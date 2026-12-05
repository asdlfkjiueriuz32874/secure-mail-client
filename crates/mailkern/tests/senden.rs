//! Versandtests gegen nachgestellte SMTP- und IMAP-Server. Nur synthetische Daten.

use std::sync::Arc;

use mailkern::account::{self, Account, NewAccount, Security, Server};
use mailkern::send::{self, Draft, Status};
use mailkern::store::{self, Db, RemoteFolder, SpecialUse, VaultDb};
use mailkern::tls::Trust;
use mailkern::{Error, imap};
use testserver::imap::{self as fake_imap, ImapServer, Shared};
use testserver::smtp::{self as fake_smtp, Misbehavior, SmtpServer};
use testserver::{HOST, TestCa, random_secret};
use tresor::{KdfParams, Vault};

fn art<T>(r: &mailkern::Result<T>) -> String {
    match r {
        Ok(_) => "Ok".into(),
        Err(e) => format!("Fehler: {e}"),
    }
}

struct Env {
    _tmp: tempfile::TempDir,
    vault: Arc<Vault>,
    ca: TestCa,
    user: String,
    password: String,
    imap_store: Shared,
    _imap: ImapServer,
    smtp: SmtpServer,
    account: Account,
}

async fn env(m: Misbehavior) -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let vault = Arc::new(
        Vault::create(
            &tmp.path().join("t"),
            &random_secret(),
            KdfParams::RECOMMENDED,
        )
        .unwrap(),
    );
    let ca = TestCa::new("Test-CA Senden");
    let user = "alice@example.org".to_string();
    let password = random_secret();
    let imap_store: Shared = Default::default();
    imap_store.lock().unwrap().create("Gesendet", &["\\Sent"]);
    let imap = ImapServer::start(fake_imap::Config {
        mode: fake_imap::Mode::ImplicitTls,
        tls: ca.server_config(&[HOST]),
        user: user.clone(),
        password: password.clone(),
        misbehavior: fake_imap::Misbehavior::None,
        store: imap_store.clone(),
    })
    .await;
    let smtp = SmtpServer::start(fake_smtp::Config {
        mode: fake_smtp::Mode::ImplicitTls,
        tls: ca.server_config(&[HOST]),
        user: user.clone(),
        password: password.clone(),
        misbehavior: m,
    })
    .await;
    let srv = |port| Server {
        host: HOST.into(),
        port,
        security: Security::Tls,
    };
    let account = vault
        .with_conn(|c, _| {
            Ok(account::create(
                c,
                NewAccount {
                    name: "Alice".into(),
                    email: user.clone(),
                    username: user.clone(),
                    imap: srv(imap.port()),
                    smtp: srv(smtp.port()),
                },
            ))
        })
        .unwrap()
        .unwrap();
    // Ordner wie nach einem Abgleich.
    vault
        .with_conn(|c, _| {
            Ok(store::sync_folders(
                c,
                &account.id,
                &[RemoteFolder {
                    name: "Gesendet".into(),
                    delimiter: Some("/".into()),
                    special_use: Some(SpecialUse::Sent),
                    selectable: true,
                }],
            ))
        })
        .unwrap()
        .unwrap();
    Env {
        _tmp: tmp,
        vault,
        ca,
        user,
        password,
        imap_store,
        _imap: imap,
        smtp,
        account,
    }
}

impl Env {
    fn db(&self) -> VaultDb {
        VaultDb::new(self.vault.clone()).unwrap()
    }
    fn trust(&self) -> Trust {
        Trust::Roots(vec![self.ca.root()])
    }
    fn enqueue(&self) -> i64 {
        let o = send::build(
            &self.account,
            Draft {
                to: vec!["Bob <bob@example.org>".into()],
                bcc: vec!["geheim@example.org".into()],
                subject: "Testversand".into(),
                body: "Hallo Bob".into(),
                ..Default::default()
            },
        )
        .unwrap();
        self.db()
            .run(|c| send::enqueue(c, &self.account.id, &o))
            .unwrap()
    }
    async fn deliver(&self, id: i64) -> mailkern::Result<Status> {
        send::deliver(&self.db(), &self.account, &self.password, &self.trust(), id).await
    }
    async fn copies(&self) -> mailkern::Result<usize> {
        let mut s = imap::connect(
            &self.account.imap,
            &self.user,
            &self.password,
            &self.trust(),
        )
        .await?;
        let r = send::store_sent_copies(&self.db(), &mut s, &self.account.id).await;
        let _ = s.logout().await;
        r
    }
    fn item(&self, id: i64) -> send::OutboxItem {
        self.db()
            .run(|c| send::list(c, &self.account.id))
            .unwrap()
            .into_iter()
            .find(|i| i.id == id)
            .unwrap()
    }
}

#[tokio::test]
async fn versand_angenommen_und_kopie_in_gesendet() {
    let e = env(Misbehavior::None).await;
    let id = e.enqueue();
    assert_eq!(e.deliver(id).await.unwrap(), Status::Accepted);
    {
        let log = e.smtp.log();
        assert_eq!(log.accepted.len(), 1);
        let m = &log.accepted[0];
        assert_eq!(m.from, "alice@example.org");
        assert!(m.rcpt.contains(&"geheim@example.org".to_string()));
        assert!(!String::from_utf8_lossy(&m.data).contains("geheim@example.org"));
    }
    assert!(!e.item(id).sent_copy);
    // Angenommen, Kopie fehlt noch: weiter im Postausgang sichtbar.
    let open = |e: &Env| e.db().run(|c| send::list_open(c, &e.account.id)).unwrap();
    assert!(open(&e).iter().any(|i| i.id == id));
    assert_eq!(e.copies().await.unwrap(), 1);
    assert!(e.item(id).sent_copy);
    // Erledigt (angenommen und in „Gesendet“): nicht mehr im Postausgang.
    assert!(!open(&e).iter().any(|i| i.id == id));
    let mut st = e.imap_store.lock().unwrap();
    let sent = &st.mailbox("Gesendet").messages;
    assert_eq!(sent.len(), 1);
    assert!(sent[0].flags.contains(&"\\Seen".to_string()));
}

#[tokio::test]
async fn abbruch_nach_daten_ist_unklar_ohne_automatisches_neusenden() {
    let e = env(Misbehavior::DropAfterData).await;
    let id = e.enqueue();
    assert_eq!(e.deliver(id).await.unwrap(), Status::Unclear);
    let item = e.item(id);
    assert_eq!(item.status, Status::Unclear);
    assert!(item.error.unwrap().contains("unklar"));
    // Kein zweiter Versuch ohne Nutzeraktion.
    let r = e.deliver(id).await;
    assert!(matches!(r, Err(Error::NotFound)), "{}", art(&r));
    assert!(
        e.db()
            .run(|c| send::queued(c, &e.account.id))
            .unwrap()
            .is_empty()
    );
    assert_eq!(e.smtp.log().unconfirmed.len(), 1);
    // Unklar → keine Kopie in „Gesendet“.
    assert_eq!(e.copies().await.unwrap(), 0);
}

#[tokio::test]
async fn erneut_senden_nur_nach_bestaetigung() {
    let e = env(Misbehavior::DropAfterData).await;
    let id = e.enqueue();
    e.deliver(id).await.unwrap();
    e.db().run(|c| send::requeue(c, &e.account.id, id)).unwrap();
    assert_eq!(e.item(id).status, Status::Queued);
}

#[tokio::test]
async fn ablehnung_ist_eindeutig() {
    let e = env(Misbehavior::RejectData).await;
    let id = e.enqueue();
    assert_eq!(e.deliver(id).await.unwrap(), Status::Rejected);
    assert!(e.item(id).error.unwrap().contains("abgelehnt"));
    assert_eq!(e.copies().await.unwrap(), 0);
}

#[tokio::test]
async fn ohne_verbindung_bleibt_der_eintrag_wartend() {
    let mut e = env(Misbehavior::None).await;
    e.account.smtp.port = {
        let l = std::net::TcpListener::bind((HOST, 0)).unwrap();
        l.local_addr().unwrap().port()
    };
    let id = e.enqueue();
    assert_eq!(e.deliver(id).await.unwrap(), Status::Queued);
    let item = e.item(id);
    assert_eq!(item.status, Status::Queued);
    assert!(item.error.is_some());
    let log = e.smtp.log();
    assert_eq!(log.accepted.len() + log.unconfirmed.len(), 0);
}

#[tokio::test]
async fn falsches_zertifikat_sendet_nichts() {
    let mut e = env(Misbehavior::None).await;
    e.ca = TestCa::new("Fremde CA");
    let id = e.enqueue();
    assert_eq!(e.deliver(id).await.unwrap(), Status::Queued);
    let log = e.smtp.log();
    assert_eq!(log.auths + log.failed_auths, 0);
    assert!(log.accepted.is_empty() && log.unconfirmed.is_empty());
}

#[tokio::test]
async fn fehlgeschlagene_ablage_holt_nur_die_kopie_nach() {
    let e = env(Misbehavior::None).await;
    let id = e.enqueue();
    e.deliver(id).await.unwrap();
    e.imap_store.lock().unwrap().append_fails = true;
    assert!(e.copies().await.is_err());
    assert!(!e.item(id).sent_copy);
    e.imap_store.lock().unwrap().append_fails = false;
    assert_eq!(e.copies().await.unwrap(), 1);
    assert!(e.item(id).sent_copy);
    assert_eq!(e.smtp.log().accepted.len(), 1, "kein erneuter SMTP-Versand");
    // Kein doppeltes Ablegen.
    assert_eq!(e.copies().await.unwrap(), 0);
    assert_eq!(
        e.imap_store
            .lock()
            .unwrap()
            .mailbox("Gesendet")
            .messages
            .len(),
        1
    );
}

#[tokio::test]
async fn unterbrochener_versand_wird_unklar() {
    let e = env(Misbehavior::None).await;
    let id = e.enqueue();
    e.vault
        .with_conn(|c, _| Ok(c.execute("UPDATE outbox SET status = 'sending' WHERE id = ?1", [id])))
        .unwrap()
        .unwrap();
    assert_eq!(e.db().run(|c| send::recover_interrupted(c)).unwrap(), 1);
    assert_eq!(e.item(id).status, Status::Unclear);
    // Im Versand befindliche Einträge lassen sich nicht verwerfen; unklare schon.
    e.db().run(|c| send::discard(c, &e.account.id, id)).unwrap();
}

#[tokio::test]
async fn gesperrt_wird_nicht_gesendet() {
    let e = env(Misbehavior::None).await;
    let id = e.enqueue();
    let alt = e.db();
    e.vault.lock();
    assert!(VaultDb::new(e.vault.clone()).is_none());
    let r = send::deliver(&alt, &e.account, &e.password, &e.trust(), id).await;
    assert!(matches!(r, Err(Error::Cancelled)), "{}", art(&r));
    let log = e.smtp.log();
    assert_eq!(log.auths, 0);
    assert!(log.accepted.is_empty());
}

#[tokio::test]
async fn kontotrennung_im_postausgang() {
    let e = env(Misbehavior::None).await;
    let id = e.enqueue();
    let mut fremd = e.account.clone();
    fremd.id = "ffffffffffffffffffffffffffffffff".into();
    let db = e.db();
    assert!(matches!(
        db.run(|c| send::discard(c, &fremd.id, id)),
        Err(Error::NotFound)
    ));
    assert!(matches!(
        db.run(|c| send::requeue(c, &fremd.id, id)),
        Err(Error::NotFound)
    ));
    let r = send::deliver(&db, &fremd, &e.password, &e.trust(), id).await;
    assert!(matches!(r, Err(Error::NotFound)), "{}", art(&r));
    assert!(db.run(|c| send::list(c, &fremd.id)).unwrap().is_empty());
    assert!(e.smtp.log().accepted.is_empty());
}
