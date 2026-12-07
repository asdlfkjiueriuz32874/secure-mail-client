//! Feature 39: gemeinsamer Posteingang aller Konten, Favoriten-Ordner,
//! Kontofarben, „Alle als gelesen“ und Abgleich eines einzelnen Ordners.
//! Kontotrennung und Negativfälle. Nur synthetische Konten und Nachrichten.

use std::sync::Arc;

use mailkern::account::{self, NewAccount, Security, Server};
use mailkern::favorites::{self, Favorite, MAX_FAVORITES};
use mailkern::store::{self, Db, NewMessage, RemoteFolder, SpecialUse, VaultDb};
use mailkern::tls::Trust;
use mailkern::{Error, imap, sync};
use testserver::imap::{Config, ImapServer, Misbehavior, Mode, Shared};
use testserver::{HOST, TestCa, random_secret};
use tresor::{KdfParams, Vault};

fn mail(subject: &str, hour: u32) -> Vec<u8> {
    format!(
        "Date: Mon, 7 Dec 2026 {hour:02}:00:00 +0000\r\nFrom: bob@example.org\r\nTo: alice@example.org\r\nSubject: {subject}\r\nMessage-ID: <{subject}@example.org>\r\n\r\nText\r\n"
    )
    .into_bytes()
}

fn neu(uid: u32, subject: &str, hour: u32, flags: &str) -> NewMessage {
    let raw = mail(subject, hour);
    NewMessage {
        uid,
        flags: flags.into(),
        size: raw.len() as u32,
        internal_date: None,
        raw: Some(raw),
        header: None,
    }
}

fn vault(tmp: &tempfile::TempDir) -> VaultDb {
    let v = Arc::new(
        Vault::create(
            &tmp.path().join("t"),
            &random_secret(),
            KdfParams::RECOMMENDED,
        )
        .unwrap(),
    );
    VaultDb::new(v).unwrap()
}

fn konto(db: &VaultDb, name: &str, email: &str) -> String {
    let s = |h: &str| Server {
        host: h.into(),
        port: 993,
        security: Security::Tls,
    };
    db.run(|c| {
        account::create(
            c,
            NewAccount {
                name: name.into(),
                email: email.into(),
                username: email.into(),
                imap: s("imap.example.org"),
                smtp: s("smtp.example.org"),
            },
        )
    })
    .unwrap()
    .id
}

/// Ordner anlegen (INBOX und „Projekte“); gibt (Posteingang, Projekte) zurück.
fn ordner(db: &VaultDb, acc: &str) -> (i64, i64) {
    let rf = |n: &str, su: Option<SpecialUse>| RemoteFolder {
        name: n.into(),
        delimiter: Some("/".into()),
        special_use: su,
        selectable: true,
    };
    db.run(|c| {
        store::sync_folders(
            c,
            acc,
            &[rf("INBOX", Some(SpecialUse::Inbox)), rf("Projekte", None)],
        )
    })
    .unwrap();
    let fs = db.run(|c| store::local_folders(c, acc)).unwrap();
    let id = |n: &str| fs.iter().find(|f| f.name == n).unwrap().id;
    for f in &fs {
        db.run(|c| store::set_uidvalidity(c, acc, f.id, 1)).unwrap();
    }
    (id("INBOX"), id("Projekte"))
}

#[test]
fn gemeinsamer_posteingang_und_kontotrennung() {
    let tmp = tempfile::tempdir().unwrap();
    let db = vault(&tmp);
    let a = konto(&db, "Privat", "alice@example.org");
    let b = konto(&db, "Firma", "alice@example.com");
    let (ai, ap) = ordner(&db, &a);
    let (bi, _) = ordner(&db, &b);
    db.run(|c| {
        store::insert_messages(
            c,
            &a,
            ai,
            1,
            vec![neu(1, "A-alt", 8, "\\Seen"), neu(2, "A-neu", 12, "")],
        )
    })
    .unwrap();
    db.run(|c| store::insert_messages(c, &b, bi, 1, vec![neu(1, "B-mitte", 10, "")]))
        .unwrap();
    // Nicht im Posteingang: erscheint nicht.
    db.run(|c| store::insert_messages(c, &a, ap, 1, vec![neu(1, "A-projekt", 13, "")]))
        .unwrap();

    let rows = db.run(|c| store::list_unified_inbox(c, 0, 100)).unwrap();
    let got: Vec<(&str, &str)> = rows
        .iter()
        .map(|r| (r.row.subject.as_str(), r.account_id.as_str()))
        .collect();
    assert_eq!(
        got,
        vec![
            ("A-neu", a.as_str()),
            ("B-mitte", b.as_str()),
            ("A-alt", a.as_str())
        ]
    );
    assert!(
        rows.iter().all(|r| (r.account_id == a && r.folder_id == ai)
            || (r.account_id == b && r.folder_id == bi))
    );
    assert!(!rows[0].row.seen && rows[2].row.seen);
    // Seiten: Grenze und Versatz.
    assert_eq!(
        db.run(|c| store::list_unified_inbox(c, 1, 1)).unwrap()[0]
            .row
            .subject,
        "B-mitte"
    );

    // Lesen über das falsche Konto bleibt gesperrt (Aktionen nutzen das Konto der Zeile).
    let b_msg = rows[1].row.id;
    assert!(matches!(
        db.run(|c| store::mark_seen(c, &a, b_msg)),
        Err(Error::NotFound)
    ));
    assert!(!matches!(
        db.run(|c| store::message_raw(c, &a, b_msg)),
        Ok(Some(_))
    ));

    // Alle als gelesen: nur dieser Ordner dieses Kontos.
    assert_eq!(db.run(|c| store::mark_folder_seen(c, &a, ai)).unwrap(), 1);
    assert_eq!(db.run(|c| store::mark_folder_seen(c, &a, ai)).unwrap(), 0);
    let (_, pend) = db.run(|c| store::pending_seen(c, &a, ai)).unwrap();
    assert_eq!(pend, vec![2]);
    let rows = db.run(|c| store::list_unified_inbox(c, 0, 100)).unwrap();
    assert!(!rows.iter().find(|r| r.account_id == b).unwrap().row.seen);
    assert!(matches!(
        db.run(|c| store::mark_folder_seen(c, &a, bi)),
        Err(Error::NotFound)
    ));
}

#[test]
fn favoriten_und_kontofarben() {
    let tmp = tempfile::tempdir().unwrap();
    let db = vault(&tmp);
    let a = konto(&db, "Privat", "alice@example.org");
    let b = konto(&db, "Firma", "alice@example.com");
    let (ai, ap) = ordner(&db, &a);
    let (_, bp) = ordner(&db, &b);
    let fav = |acc: &str, f: i64| Favorite {
        account_id: acc.into(),
        folder_id: f,
    };

    assert!(db.run(|c| favorites::list(c)).unwrap().is_empty());
    // Reihenfolge bleibt, Dubletten entfallen.
    let saved = db
        .run(|c| favorites::set(c, &[fav(&b, bp), fav(&a, ai), fav(&b, bp)]))
        .unwrap();
    assert_eq!(saved, vec![fav(&b, bp), fav(&a, ai)]);
    assert_eq!(db.run(|c| favorites::list(c)).unwrap(), saved);
    // Ordner eines fremden Kontos bzw. unbekannter Ordner: abgelehnt, Liste unverändert.
    assert!(matches!(
        db.run(|c| favorites::set(c, &[fav(&a, bp)])),
        Err(Error::NotFound)
    ));
    assert!(matches!(
        db.run(|c| favorites::set(c, &[fav(&a, 999_999)])),
        Err(Error::NotFound)
    ));
    let zu_viele: Vec<Favorite> = (0..=MAX_FAVORITES).map(|_| fav(&a, ai)).collect();
    assert!(matches!(
        db.run(|c| favorites::set(c, &zu_viele)),
        Err(Error::InvalidInput(_))
    ));
    assert_eq!(db.run(|c| favorites::list(c)).unwrap(), saved);
    // Ordner auf dem Server gelöscht: Favorit entfällt beim Lesen.
    db.run(|c| {
        store::sync_folders(
            c,
            &b,
            &[RemoteFolder {
                name: "INBOX".into(),
                delimiter: Some("/".into()),
                special_use: Some(SpecialUse::Inbox),
                selectable: true,
            }],
        )
    })
    .unwrap();
    assert_eq!(db.run(|c| favorites::list(c)).unwrap(), vec![fav(&a, ai)]);
    db.run(|c| favorites::set(c, &[fav(&a, ap), fav(&a, ai)]))
        .unwrap();

    // Kontofarben: nur Palette, nur bekannte Konten; None setzt zurück.
    assert!(db.run(|c| favorites::colors(c)).unwrap().is_empty());
    db.run(|c| favorites::set_color(c, &a, Some("green")))
        .unwrap();
    let m = db
        .run(|c| favorites::set_color(c, &b, Some("purple")))
        .unwrap();
    assert_eq!(m.get(&a).map(String::as_str), Some("green"));
    assert_eq!(m.get(&b).map(String::as_str), Some("purple"));
    assert!(matches!(
        db.run(|c| favorites::set_color(c, &a, Some("#ff0000"))),
        Err(Error::InvalidInput(_))
    ));
    assert!(matches!(
        db.run(|c| favorites::set_color(c, "unbekannt", Some("red"))),
        Err(Error::NotFound)
    ));
    let m = db.run(|c| favorites::set_color(c, &b, None)).unwrap();
    assert!(!m.contains_key(&b));
    // Konto gelöscht: Farbe und Favoriten verschwinden.
    db.run(|c| account::delete(c, &a)).unwrap();
    assert!(db.run(|c| favorites::colors(c)).unwrap().is_empty());
    assert!(db.run(|c| favorites::list(c)).unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn nur_einen_ordner_abgleichen() {
    let tmp = tempfile::tempdir().unwrap();
    let vault = Arc::new(
        Vault::create(
            &tmp.path().join("t"),
            &random_secret(),
            KdfParams::RECOMMENDED,
        )
        .unwrap(),
    );
    let ca = TestCa::new("Test-CA Ordnerabgleich");
    let shared: Shared = Default::default();
    {
        let mut st = shared.lock().unwrap();
        st.create("Projekte", &[]);
        st.add("INBOX", &mail("Start", 8), &[]);
        st.add("Projekte", &mail("Plan", 9), &[]);
    }
    let user = "alice@example.org".to_string();
    let password = random_secret();
    let server = ImapServer::start(Config {
        mode: Mode::ImplicitTls,
        tls: ca.server_config(&[HOST]),
        user: user.clone(),
        password: password.clone(),
        misbehavior: Misbehavior::None,
        store: shared.clone(),
    })
    .await;
    let db = VaultDb::new(vault.clone()).unwrap();
    let acc = konto(&db, "Privat", &user);
    let srv = Server {
        host: HOST.into(),
        port: server.port(),
        security: Security::Tls,
    };
    let trust = Trust::Roots(vec![ca.root()]);
    let mut s = imap::connect(&srv, &user, &password, &trust).await.unwrap();
    sync::sync_account(&mut s, &acc, &db).await.unwrap();
    let fs = db.run(|c| store::local_folders(c, &acc)).unwrap();
    let id = |n: &str| fs.iter().find(|f| f.name == n).unwrap().id;
    let count = |f: i64| {
        db.run(|c| store::list_messages(c, &acc, f, 0, 100))
            .unwrap()
            .len()
    };
    assert_eq!((count(id("INBOX")), count(id("Projekte"))), (1, 1));

    {
        let mut st = shared.lock().unwrap();
        st.add("INBOX", &mail("Neu-Inbox", 10), &[]);
        st.add("Projekte", &mail("Neu-Projekt", 11), &[]);
    }
    let r = sync::sync_single_folder(&mut s, &acc, id("Projekte"), &db)
        .await
        .unwrap();
    assert_eq!((r.folders, r.new_messages), (1, 1));
    // Nur „Projekte“ ist neu geladen, der Posteingang noch nicht.
    assert_eq!((count(id("INBOX")), count(id("Projekte"))), (1, 2));
    // Unbekannter Ordner bzw. Ordner eines anderen Kontos.
    assert!(matches!(
        sync::sync_single_folder(&mut s, &acc, 999_999, &db).await,
        Err(Error::NotFound)
    ));
    let other = konto(&db, "Firma", "alice@example.com");
    assert!(matches!(
        sync::sync_single_folder(&mut s, &other, id("Projekte"), &db).await,
        Err(Error::NotFound)
    ));
    let _ = s.logout().await;
}
