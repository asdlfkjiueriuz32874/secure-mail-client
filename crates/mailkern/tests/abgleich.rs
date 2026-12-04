//! IMAP-Abgleich gegen den nachgestellten Server. Nur synthetische Daten.

use std::fs;
use std::sync::Arc;
use std::time::Duration;

use mailkern::account::{self, NewAccount, Security, Server};
use mailkern::store::{self, Db, VaultDb};
use mailkern::tls::Trust;
use mailkern::{Error, imap, mime, sync};
use testserver::imap::{Config, ImapServer, Misbehavior, Mode, Shared};
use testserver::{HOST, TestCa, random_secret};
use tresor::{KdfParams, Vault};

/// Art des Ergebnisses für Testmeldungen, ohne Inhalte.
fn art<T>(r: &mailkern::Result<T>) -> String {
    match r {
        Ok(_) => "Ok".into(),
        Err(e) => format!("Fehler: {e}"),
    }
}

const KANARIE: &str = "KANARIE-abgleich-91c4-nur-test";

fn mail(nr: u32, subject: &str) -> Vec<u8> {
    format!(
        "From: Absender {nr} <absender{nr}@example.org>\r\nTo: alice@example.org\r\nSubject: {subject}\r\nDate: Wed, 02 Dec 2026 1{}:00:00 +0000\r\nMessage-ID: <{nr}@example.org>\r\n\r\nText {nr} {KANARIE}\r\n",
        nr % 10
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
    master: String,
}

async fn env() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let master = random_secret();
    let vault =
        Arc::new(Vault::create(&tmp.path().join("t"), &master, KdfParams::RECOMMENDED).unwrap());
    let ca = TestCa::new("Test-CA Abgleich");
    let store: Shared = Default::default();
    {
        let mut st = store.lock().unwrap();
        st.create("Gesendet", &["\\Sent"]);
        st.create("Entw&APw-rfe", &["\\Drafts"]);
        st.create("Gruppe", &["\\Noselect"]);
        st.add("INBOX", &mail(1, "Erste"), &["\\Seen"]);
        st.add("INBOX", &mail(2, "Zweite"), &[]);
        st.add("INBOX", &mail(3, "Dritte"), &["\\Flagged"]);
        st.add("Gesendet", &mail(4, "Gesendete"), &["\\Seen"]);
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
    Env {
        _tmp: tmp,
        vault,
        ca,
        user,
        password,
        store,
        server,
        master,
    }
}

impl Env {
    fn imap(&self) -> Server {
        Server {
            host: HOST.into(),
            port: self.server.port(),
            security: Security::Tls,
        }
    }

    fn account(&self, name: &str) -> account::Account {
        let n = NewAccount {
            name: name.into(),
            email: self.user.clone(),
            username: self.user.clone(),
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
        self.vault
            .with_conn(|c, _| Ok(account::create(c, n)))
            .unwrap()
            .unwrap()
    }

    fn db(&self) -> VaultDb {
        VaultDb::new(self.vault.clone()).unwrap()
    }

    async fn sync(&self, account: &str) -> mailkern::Result<sync::Report> {
        let mut s = imap::connect(
            &self.imap(),
            &self.user,
            &self.password,
            &Trust::Roots(vec![self.ca.root()]),
        )
        .await?;
        let r = sync::sync_account(&mut s, account, &self.db()).await;
        let _ = s.logout().await;
        r
    }

    fn folders(&self, account: &str) -> Vec<store::FolderView> {
        self.db().run(|c| store::list_folders(c, account)).unwrap()
    }

    fn folder_id(&self, account: &str, special: &str) -> i64 {
        self.folders(account)
            .into_iter()
            .find(|f| f.special_use.as_deref() == Some(special))
            .unwrap()
            .id
    }
}

#[tokio::test]
async fn erster_abgleich_laedt_ordner_und_nachrichten() {
    let e = env().await;
    let a = e.account("Test");
    let r = e.sync(&a.id).await.unwrap();
    assert_eq!(r.folders, 4);
    assert_eq!(r.new_messages, 4);

    let folders = e.folders(&a.id);
    let names: Vec<&str> = folders.iter().map(|f| f.display_name.as_str()).collect();
    assert_eq!(names[0], "INBOX");
    assert!(names.contains(&"Entwürfe"));
    let inbox = &folders[0];
    assert_eq!((inbox.total, inbox.unread), (3, 2));
    assert!(
        !folders
            .iter()
            .find(|f| f.name == "Gruppe")
            .unwrap()
            .selectable
    );

    let msgs = e
        .db()
        .run(|c| store::list_messages(c, &a.id, inbox.id, 0, 50))
        .unwrap();
    assert_eq!(msgs.len(), 3);
    let dritte = msgs.iter().find(|m| m.subject == "Dritte").unwrap();
    assert!(dritte.flagged && !dritte.seen);
    assert_eq!(dritte.from, "Absender 3 <absender3@example.org>");

    let raw = e
        .db()
        .run(|c| store::message_raw(c, &a.id, dritte.id))
        .unwrap()
        .unwrap();
    let v = mime::view(&raw).unwrap();
    assert!(v.text.contains("Text 3"));
}

#[tokio::test]
async fn folgeabgleich_neue_geloeschte_und_markierungen() {
    let e = env().await;
    let a = e.account("Test");
    e.sync(&a.id).await.unwrap();
    {
        let mut st = e.store.lock().unwrap();
        st.add("INBOX", &mail(5, "Neu"), &[]);
        let inbox = st.mailbox("INBOX");
        inbox.messages.retain(|m| m.uid != 1);
        inbox
            .messages
            .iter_mut()
            .find(|m| m.uid == 2)
            .unwrap()
            .flags = vec!["\\Seen".into()];
    }
    let r = e.sync(&a.id).await.unwrap();
    assert_eq!((r.new_messages, r.removed), (1, 1));
    let inbox = e.folders(&a.id)[0].clone();
    // Zweite jetzt gelesen; Dritte und Neu ungelesen.
    assert_eq!((inbox.total, inbox.unread), (3, 2));
    let msgs = e
        .db()
        .run(|c| store::list_messages(c, &a.id, inbox.id, 0, 50))
        .unwrap();
    assert!(msgs.iter().find(|m| m.subject == "Zweite").unwrap().seen);
    assert!(msgs.iter().all(|m| m.subject != "Erste"));

    // Ohne Änderung: nichts Neues.
    let r = e.sync(&a.id).await.unwrap();
    assert_eq!((r.new_messages, r.removed, r.reset_folders), (0, 0, 0));
}

#[tokio::test]
async fn abgleich_veraendert_den_server_nicht() {
    let e = env().await;
    let a = e.account("Test");
    e.sync(&a.id).await.unwrap();
    e.sync(&a.id).await.unwrap();
    let st = e.store.lock().unwrap();
    assert_eq!(
        st.write_commands, 0,
        "Abgleich darf nur lesen (EXAMINE, FETCH, SEARCH)"
    );
}

#[tokio::test]
async fn uidvalidity_wechsel_verwirft_lokalen_stand() {
    let e = env().await;
    let a = e.account("Test");
    e.sync(&a.id).await.unwrap();
    let inbox = e.folder_id(&a.id, "inbox");
    let vorher = e
        .db()
        .run(|c| store::list_messages(c, &a.id, inbox, 0, 50))
        .unwrap();

    {
        let mut st = e.store.lock().unwrap();
        let m = st.mailbox("INBOX");
        m.messages.reverse(); // andere Nachricht unter derselben UID
    }
    e.store.lock().unwrap().renumber("INBOX");
    let r = e.sync(&a.id).await.unwrap();
    assert_eq!(r.reset_folders, 1);
    let nachher = e
        .db()
        .run(|c| store::list_messages(c, &a.id, inbox, 0, 50))
        .unwrap();
    assert_eq!(nachher.len(), 3);
    // Alte lokale Einträge (und ihre IDs) sind verworfen.
    for alt in &vorher {
        assert!(nachher.iter().all(|n| n.id != alt.id));
    }
}

#[tokio::test]
async fn ergebnis_zum_alten_uidvalidity_wird_abgewiesen() {
    let e = env().await;
    let a = e.account("Test");
    e.sync(&a.id).await.unwrap();
    let inbox = e.folder_id(&a.id, "inbox");
    // Ein Auftrag mit alter UIDVALIDITY (1000) nach dem Wechsel auf 2000.
    e.db()
        .run(|c| store::set_uidvalidity(c, &a.id, inbox, 2000))
        .unwrap();
    let r = e.db().run(|c| {
        store::insert_messages(
            c,
            &a.id,
            inbox,
            1000,
            vec![store::NewMessage {
                uid: 99,
                flags: String::new(),
                size: 1,
                internal_date: None,
                raw: Some(mail(9, "Alt")),
                header: None,
            }],
        )
    });
    assert!(matches!(r, Err(Error::UidValidityChanged)), "{}", art(&r));
}

#[tokio::test]
async fn sperre_waehrend_abgleich_bricht_ab() {
    let e = env().await;
    let a = e.account("Test");
    {
        let mut st = e.store.lock().unwrap();
        for i in 10..70 {
            st.add("INBOX", &mail(i, "Viele"), &[]);
        }
        st.fetch_delay = Duration::from_millis(20);
    }
    let vault = e.vault.clone();
    let sperre = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(400)).await;
        tokio::task::spawn_blocking(move || vault.lock())
            .await
            .unwrap();
    });
    let r = e.sync(&a.id).await;
    sperre.await.unwrap();
    assert!(matches!(r, Err(Error::Cancelled)), "{}", art(&r));
    assert!(!e.vault.is_unlocked());

    // Nach erneutem Entsperren: alte Sitzung schreibt nichts mehr.
    let alte_db = VaultDb::new(e.vault.clone());
    assert!(alte_db.is_none(), "gesperrt: keine Datenbank-Sitzung");
    e.vault.unlock(&e.master).unwrap();
    let neue_db = e.db();
    let inbox = e.folder_id(&a.id, "inbox");
    let teil = neue_db
        .run(|c| store::list_messages(c, &a.id, inbox, 0, 500))
        .unwrap()
        .len();
    assert!(
        teil < 63,
        "Abgleich darf nicht vollständig durchgelaufen sein ({teil})"
    );

    // Ein weiterer Abgleich holt den Rest.
    e.store.lock().unwrap().fetch_delay = Duration::ZERO;
    e.sync(&a.id).await.unwrap();
    let alle = e
        .db()
        .run(|c| store::list_messages(c, &a.id, inbox, 0, 500))
        .unwrap()
        .len();
    assert_eq!(alle, 63);
}

#[tokio::test]
async fn alte_sitzung_schreibt_nach_entsperren_nicht() {
    let e = env().await;
    let a = e.account("Test");
    let alt = e.db();
    e.vault.lock();
    e.vault.unlock(&e.master).unwrap();
    let r = alt.run(|c| store::local_folders(c, &a.id));
    assert!(matches!(r, Err(Error::Cancelled)), "{}", art(&r));
}

#[tokio::test]
async fn kontotrennung() {
    let e = env().await;
    let a = e.account("A");
    let b = e.account("B");
    e.sync(&a.id).await.unwrap();
    let inbox_a = e.folder_id(&a.id, "inbox");
    let msg_a = e
        .db()
        .run(|c| store::list_messages(c, &a.id, inbox_a, 0, 1))
        .unwrap()[0]
        .id;

    // Zugriff über Konto B auf Objekte aus Konto A wird abgewiesen.
    let db = e.db();
    assert!(matches!(
        db.run(|c| store::list_messages(c, &b.id, inbox_a, 0, 10)),
        Err(Error::NotFound)
    ));
    assert!(matches!(
        db.run(|c| store::message_raw(c, &b.id, msg_a)),
        Err(Error::NotFound)
    ));
    assert!(
        db.run(|c| store::list_folders(c, &b.id))
            .unwrap()
            .is_empty()
    );

    // Auch direkt in der Datenbank: Nachricht von B in Ordner von A unmöglich.
    let r = e.vault.with_conn(|c, _| {
        Ok(c.execute(
            "INSERT INTO messages (account_id, folder_id, uid, size, state) VALUES (?1, ?2, 999, 1, 'ok')",
            rusqlite::params![b.id, inbox_a],
        ))
    });
    assert!(
        r.unwrap().is_err(),
        "Fremdschlüssel muss Kontomischung verhindern"
    );
}

#[tokio::test]
async fn konto_loeschen_entfernt_ordner_und_nachrichten() {
    let e = env().await;
    let a = e.account("A");
    e.sync(&a.id).await.unwrap();
    e.vault
        .with_conn(|c, _| Ok(account::delete(c, &a.id)))
        .unwrap()
        .unwrap();
    let n: i64 = e
        .vault
        .with_conn(|c, _| Ok(c.query_row("SELECT count(*) FROM messages", [], |r| r.get(0))?))
        .unwrap();
    assert_eq!(n, 0);
}

#[tokio::test]
async fn zu_grosse_nachricht_nur_mit_kopfzeilen() {
    let e = env().await;
    let a = e.account("A");
    let mut gross = b"From: gross@example.org\r\nSubject: Riesig\r\n\r\n".to_vec();
    gross.resize(mime::MAX_MESSAGE + 10, b'x');
    e.store.lock().unwrap().add("INBOX", &gross, &[]);
    e.sync(&a.id).await.unwrap();
    let inbox = e.folder_id(&a.id, "inbox");
    let msgs = e
        .db()
        .run(|c| store::list_messages(c, &a.id, inbox, 0, 50))
        .unwrap();
    let g = msgs.iter().find(|m| m.subject == "Riesig").unwrap();
    assert_eq!(g.state, "too_large");
    assert!(
        e.db()
            .run(|c| store::message_raw(c, &a.id, g.id))
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn nachrichten_nicht_im_klartext_auf_der_platte() {
    let e = env().await;
    let a = e.account("A");
    e.sync(&a.id).await.unwrap();
    let dir = e.vault.dir().to_owned();
    let pruefen = || {
        for entry in fs::read_dir(&dir).unwrap() {
            let inhalt = fs::read(entry.unwrap().path()).unwrap();
            assert!(
                !inhalt
                    .windows(KANARIE.len())
                    .any(|w| w == KANARIE.as_bytes())
            );
            assert!(!inhalt.windows(6).any(|w| w == b"Zweite"));
        }
    };
    pruefen();
    e.vault.lock();
    pruefen();
}

// ------------------------------------------------ CONDSTORE (Etappe 14)

fn flags_of(e: &Env, account: &str, folder: i64) -> Vec<(String, bool)> {
    e.db()
        .run(|c| store::list_messages(c, account, folder, 0, 100))
        .unwrap()
        .into_iter()
        .map(|m| (m.subject, m.flagged))
        .collect()
}

#[tokio::test]
async fn condstore_holt_nur_geaenderte_markierungen() {
    let e = env().await;
    e.store.lock().unwrap().condstore = true;
    let a = e.account("Test");
    e.sync(&a.id).await.unwrap();
    let inbox = e.folder_id(&a.id, "inbox");
    let voll = e.store.lock().unwrap().full_flag_fetches;

    // Nichts geändert: keine Markierungen geholt.
    let r = e.sync(&a.id).await.unwrap();
    assert_eq!(r.flag_changes, 0);
    {
        let st = e.store.lock().unwrap();
        assert_eq!(st.full_flag_fetches, voll, "kein vollständiger Abruf");
        assert_eq!(st.changedsince_fetches, 0);
    }

    // Ein anderes Programm markiert „Zweite“: nur diese Änderung kommt.
    e.store
        .lock()
        .unwrap()
        .set_flags("INBOX", 2, &["\\Flagged"]);
    let r = e.sync(&a.id).await.unwrap();
    assert_eq!(r.flag_changes, 1);
    assert_eq!(e.store.lock().unwrap().changedsince_fetches, 1);
    assert!(
        flags_of(&e, &a.id, inbox)
            .iter()
            .any(|(s, f)| s == "Zweite" && *f)
    );

    // Neue Nachricht und Löschung funktionieren weiter (UID-Liste).
    e.store.lock().unwrap().add("INBOX", &mail(5, "Neue"), &[]);
    e.store
        .lock()
        .unwrap()
        .mailbox("INBOX")
        .messages
        .retain(|m| m.uid != 1);
    let r = e.sync(&a.id).await.unwrap();
    assert_eq!(r.new_messages, 1);
    assert_eq!(r.removed, 1);
}

#[tokio::test]
async fn ohne_condstore_wie_bisher() {
    let e = env().await;
    let a = e.account("Test");
    e.sync(&a.id).await.unwrap();
    let vorher = e.store.lock().unwrap().full_flag_fetches;
    e.sync(&a.id).await.unwrap();
    let st = e.store.lock().unwrap();
    assert!(
        st.full_flag_fetches > vorher,
        "ohne CONDSTORE immer vollständig"
    );
    assert_eq!(st.changedsince_fetches, 0);
}

#[tokio::test]
async fn condstore_nach_neuer_uidvalidity_vollstaendig() {
    let e = env().await;
    e.store.lock().unwrap().condstore = true;
    let a = e.account("Test");
    e.sync(&a.id).await.unwrap();
    let voll = e.store.lock().unwrap().full_flag_fetches;
    e.store.lock().unwrap().renumber("INBOX");
    let r = e.sync(&a.id).await.unwrap();
    assert_eq!(r.reset_folders, 1);
    // Neu geladen, alter CONDSTORE-Stand verworfen; danach wieder ohne Abruf.
    let nach = e.store.lock().unwrap().full_flag_fetches;
    assert!(nach >= voll);
    e.sync(&a.id).await.unwrap();
    assert_eq!(e.store.lock().unwrap().changedsince_fetches, 0);
}
