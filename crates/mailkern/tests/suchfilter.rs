//! Etappe 18: Suchfilter (lokal) und Server-Suche (IMAP UID SEARCH).
//! Nur synthetische Daten; Passwörter zur Laufzeit erzeugt.

use std::sync::Arc;

use mailkern::account::{self, NewAccount, Security, Server};
use mailkern::search::{self, Scope};
use mailkern::store::{self, Db, VaultDb};
use mailkern::tls::Trust;
use mailkern::{Error, imap, sync};
use testserver::imap::{Config, ImapServer, Misbehavior, Mode, Shared};
use testserver::{HOST, TestCa, random_secret};
use tresor::{KdfParams, Vault};

fn mail(from: &str, to: &str, subject: &str, date: &str, body: &str) -> Vec<u8> {
    format!(
        "From: {from}\r\nTo: {to}\r\nSubject: {subject}\r\nDate: {date}\r\nMessage-ID: <{}@example.org>\r\n\r\n{body}\r\n",
        subject.replace(' ', "-")
    )
    .into_bytes()
}

fn mit_anhang(from: &str, subject: &str, date: &str) -> Vec<u8> {
    format!(
        "From: {from}\r\nTo: alice@example.org\r\nSubject: {subject}\r\nDate: {date}\r\nMIME-Version: 1.0\r\n\
         Content-Type: multipart/mixed; boundary=\"b\"\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nSiehe Anhang\r\n\
         --b\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; filename=\"plan.pdf\"\r\n\r\n%PDF-1.4\r\n--b--\r\n"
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
    let ca = TestCa::new("Test-CA Suche");
    let store: Shared = Default::default();
    {
        let mut st = store.lock().unwrap();
        st.add(
            "INBOX",
            &mail(
                "Bob Beispiel <bob@example.org>",
                "alice@example.org",
                "Angebot Frühjahr",
                "Tue, 01 Dec 2026 10:00:00 +0000",
                "Preise im Anhang folgen",
            ),
            &["\\Seen"],
        );
        st.add(
            "INBOX",
            &mail(
                "Carol <carol@example.org>",
                "team@example.org",
                "Teamtreffen",
                "Thu, 03 Dec 2026 09:00:00 +0000",
                "Dienstag um zehn",
            ),
            &[],
        );
        st.add(
            "INBOX",
            &mit_anhang(
                "Bob Beispiel <bob@example.org>",
                "Plan",
                "Fri, 04 Dec 2026 08:00:00 +0000",
            ),
            &["\\Seen", "\\Flagged"],
        );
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
    }
}

impl Env {
    fn db(&self) -> VaultDb {
        VaultDb::new(self.vault.clone()).unwrap()
    }

    fn account(&self) -> account::Account {
        let s = |h: &str, p| Server {
            host: h.into(),
            port: p,
            security: Security::Tls,
        };
        self.db()
            .run(|c| {
                account::create(
                    c,
                    NewAccount {
                        name: "Alice".into(),
                        email: self.user.clone(),
                        username: self.user.clone(),
                        imap: s("imap.example.org", 993),
                        smtp: s("smtp.example.org", 465),
                    },
                )
            })
            .unwrap()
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

    async fn sync(&self, account: &str) {
        let mut s = self.session().await;
        sync::sync_account(&mut s, account, &self.db())
            .await
            .unwrap();
        let _ = s.logout().await;
    }

    fn inbox(&self, account: &str) -> i64 {
        self.db()
            .run(|c| store::list_folders(c, account))
            .unwrap()
            .into_iter()
            .find(|f| f.name == "INBOX")
            .unwrap()
            .id
    }

    fn suche(&self, q: &str) -> Vec<String> {
        let mut v: Vec<String> = self
            .db()
            .run(|c| search::search_in_zone(c, q, &Scope::default(), &jiff::tz::TimeZone::UTC))
            .unwrap()
            .into_iter()
            .map(|h| h.row.subject)
            .collect();
        v.sort();
        v
    }
}

#[tokio::test]
async fn lokale_filter() {
    let e = env().await;
    let a = e.account();
    e.sync(&a.id).await;

    assert_eq!(e.suche("from:bob"), vec!["Angebot Frühjahr", "Plan"]);
    assert_eq!(e.suche("von:carol"), vec!["Teamtreffen"]);
    assert_eq!(
        e.suche("from:\"Bob Beispiel\""),
        vec!["Angebot Frühjahr", "Plan"]
    );
    assert_eq!(e.suche("to:team"), vec!["Teamtreffen"]);
    assert_eq!(e.suche("subject:angebot"), vec!["Angebot Frühjahr"]);
    assert_eq!(e.suche("betreff:plan"), vec!["Plan"]);
    // Feld zählt: „Anhang“ steht im Text, nicht im Betreff.
    assert!(e.suche("subject:anhang").is_empty());
    assert_eq!(e.suche("anhang"), vec!["Angebot Frühjahr", "Plan"]);
    // Nur Filter ohne Wörter.
    assert_eq!(e.suche("has:attachment"), vec!["Plan"]);
    assert_eq!(e.suche("hat:anhang from:bob"), vec!["Plan"]);
    assert_eq!(e.suche("is:unread"), vec!["Teamtreffen"]);
    assert_eq!(e.suche("ist:markiert"), vec!["Plan"]);
    // Datum: after = am oder nach, before = vor dem Tag.
    assert_eq!(e.suche("after:2026-12-03"), vec!["Plan", "Teamtreffen"]);
    assert_eq!(e.suche("before:2026-12-03"), vec!["Angebot Frühjahr"]);
    assert_eq!(
        e.suche("nach:2026-12-02 vor:2026-12-04"),
        vec!["Teamtreffen"]
    );
    assert_eq!(e.suche("from:bob after:2026-12-02"), vec!["Plan"]);
    // Kombination mit freiem Wort.
    assert_eq!(e.suche("from:bob preise"), vec!["Angebot Frühjahr"]);
}

#[tokio::test]
async fn filter_negativfaelle() {
    let e = env().await;
    let a = e.account();
    e.sync(&a.id).await;
    // Ungültiges Datum: klare Meldung, keine Suche.
    assert!(matches!(
        e.db()
            .run(|c| search::search(c, "after:03.12.2026", &Scope::default())),
        Err(Error::InvalidInput(_))
    ));
    // FTS-Syntax in Werten wirkt nicht (Spalten setzt nur der Kern).
    assert!(e.suche("from:\"bob\" OR subject:x").is_empty());
    assert!(e.suche("from:bob) OR (carol").is_empty());
    assert!(
        e.suche("body:Dienstag").is_empty(),
        "unbekannter Schlüssel ist ein Wort"
    );
    assert!(e.suche("from:* subject:*").is_empty());
    assert!(e.suche("from:\"").is_empty());
    // Zu lang.
    assert!(
        e.db()
            .run(|c| search::search(c, &"x".repeat(501), &Scope::default()))
            .is_err()
    );
}

#[test]
fn imap_kriterien_sicher() {
    let q =
        search::parse("from:\"bob OR ALL\" angebot after:2026-12-01 before:2026-12-24 is:unread")
            .unwrap();
    let c = search::imap_criteria(&q).unwrap();
    assert_eq!(
        c,
        "TEXT \"angebot\" FROM \"bob OR ALL\" SINCE 1-Dec-2026 BEFORE 24-Dec-2026 UNSEEN"
    );
    assert!(!c.contains('\\') && !c.contains('\r') && !c.contains('\n'));
    // Backslash, unpaarige Anführungszeichen, Zeilenumbruch: bleiben Text.
    let q = search::parse("from:\"bob\\\" OR ALL\" x").unwrap();
    let c = search::imap_criteria(&q).unwrap();
    assert!(
        !c.contains('\\') && c.matches('"').count().is_multiple_of(2),
        "{c}"
    );
    let q = search::parse("from:\"x\r\nA1 LOGOUT\"").unwrap();
    let c = search::imap_criteria(&q).unwrap();
    assert!(!c.contains('\r') && !c.contains('\n'), "{c}");
    // Nicht-ASCII nur mit CHARSET UTF-8.
    let c = search::imap_criteria(&search::parse("frühjahr").unwrap()).unwrap();
    assert_eq!(c, "CHARSET UTF-8 TEXT \"frühjahr\"");
    // Nichts zu suchen: keine Anfrage (kein „ALL“).
    assert!(search::imap_criteria(&search::parse("has:attachment").unwrap()).is_none());
    assert!(search::imap_criteria(&search::parse("  ").unwrap()).is_none());
}

#[tokio::test]
async fn server_suche_laedt_fehlende_treffer() {
    let e = env().await;
    let a = e.account();
    e.sync(&a.id).await;
    let inbox = e.inbox(&a.id);
    // Neu auf dem Server, lokal noch nicht abgeglichen.
    e.store.lock().unwrap().add(
        "INBOX",
        &mail(
            "Bob Beispiel <bob@example.org>",
            "alice@example.org",
            "Nachtrag",
            "Fri, 04 Dec 2026 12:00:00 +0000",
            "Noch ein Angebot",
        ),
        &[],
    );
    let q = search::parse("from:bob angebot").unwrap();
    let crit = search::imap_criteria(&q).unwrap();
    let mut s = e.session().await;
    let uids = sync::server_search(&mut s, &a.id, inbox, "INBOX", &crit, &e.db())
        .await
        .unwrap();
    assert_eq!(uids.len(), 2, "Angebot Frühjahr und Nachtrag");
    assert_eq!(
        e.store.lock().unwrap().searches,
        vec!["TEXT \"angebot\" FROM \"bob\"".to_string()]
    );
    let hits = e
        .db()
        .run(|c| search::hits_for_uids(c, &a.id, inbox, &uids, false))
        .unwrap();
    let mut s2: Vec<_> = hits.iter().map(|h| h.row.subject.clone()).collect();
    s2.sort();
    assert_eq!(
        s2,
        vec!["Angebot Frühjahr", "Nachtrag"],
        "fehlender Treffer nachgeladen"
    );
    // has:attachment prüft der Kern lokal.
    let alle = sync::server_search(&mut s, &a.id, inbox, "INBOX", "FROM \"bob\"", &e.db())
        .await
        .unwrap();
    let mit = e
        .db()
        .run(|c| search::hits_for_uids(c, &a.id, inbox, &alle, true))
        .unwrap();
    assert_eq!(mit.len(), 1);
    assert_eq!(mit[0].row.subject, "Plan");
    let _ = s.logout().await;
}

#[tokio::test]
async fn server_suche_bricht_bei_geaenderter_uidvalidity_ab() {
    let e = env().await;
    let a = e.account();
    e.sync(&a.id).await;
    let inbox = e.inbox(&a.id);
    {
        let mut st = e.store.lock().unwrap();
        st.mailbox("INBOX").uidvalidity += 1;
    }
    let mut s = e.session().await;
    let r = sync::server_search(&mut s, &a.id, inbox, "INBOX", "FROM \"bob\"", &e.db()).await;
    assert!(matches!(r, Err(Error::UidValidityChanged)));
    assert!(
        e.store.lock().unwrap().searches.is_empty(),
        "keine Suche abgeschickt"
    );
    // Lokale Daten unverändert.
    assert_eq!(e.suche("from:bob").len(), 2);
}

#[tokio::test]
async fn server_suche_nur_im_eigenen_konto() {
    let e = env().await;
    let a = e.account();
    e.sync(&a.id).await;
    let inbox = e.inbox(&a.id);
    // Fremdes Konto mit derselben Ordnernummer: abgelehnt.
    let mut s = e.session().await;
    let r = sync::server_search(
        &mut s,
        "fremdes-konto",
        inbox,
        "INBOX",
        "FROM \"bob\"",
        &e.db(),
    )
    .await;
    assert!(r.is_err());
    assert!(e.store.lock().unwrap().searches.is_empty());
}
