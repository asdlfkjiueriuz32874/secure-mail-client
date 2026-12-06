//! Etappe 14: Anhänge beim Schreiben (im Tresor, an Entwürfe gebunden,
//! Kontotrennung) und Adressvorschläge aus den Kontakten. Nur synthetische
//! Daten.

use std::sync::Arc;

use mailkern::Error;
use mailkern::account::{self, NewAccount, Security, Server};
use mailkern::dav::{self, ical, store as dstore};
use mailkern::drafts::{self, DraftData, ReplyMeta};
use mailkern::send::{self, Draft};
use mailkern::store::{Db, VaultDb};
use tresor::{KdfParams, Vault};

fn env() -> (
    tempfile::TempDir,
    VaultDb,
    account::Account,
    account::Account,
) {
    let tmp = tempfile::tempdir().unwrap();
    let vault = Arc::new(
        Vault::create(
            &tmp.path().join("t"),
            &testserver::random_secret(),
            KdfParams::RECOMMENDED,
        )
        .unwrap(),
    );
    let db = VaultDb::new(vault).unwrap();
    let s = |h: &str| Server {
        host: h.into(),
        port: 993,
        security: Security::Tls,
    };
    let konto = |n: &str, e: &str| {
        db.run(|c| {
            account::create(
                c,
                NewAccount {
                    name: n.into(),
                    email: e.into(),
                    username: e.into(),
                    imap: s("imap.example.org"),
                    smtp: s("smtp.example.org"),
                },
            )
        })
        .unwrap()
    };
    let a = konto("Alice", "alice@example.org");
    let b = konto("Bob", "bob@example.org");
    (tmp, db, a, b)
}

#[test]
fn anhaenge_im_tresor_und_an_entwurf_gebunden() {
    let (_t, db, a, b) = env();
    let r = db
        .run(|c| drafts::add_attachment(c, &a.id, "../../etc/Bericht.pdf", b"%PDF-1.4 Inhalt"))
        .unwrap();
    assert!(
        !r.name.contains('/') && r.name.ends_with("Bericht.pdf"),
        "Name ohne Pfadtrenner"
    );
    assert_eq!(r.mime, "application/pdf");
    assert_eq!(r.size, 15);
    // Leere Datei wird abgelehnt.
    assert!(matches!(
        db.run(|c| drafts::add_attachment(c, &a.id, "leer.txt", b"")),
        Err(Error::InvalidInput(_))
    ));
    // Fremdes Konto kann den Anhang weder laden noch löschen.
    assert!(matches!(
        db.run(|c| drafts::load_attachments(c, &b.id, &[r.id])),
        Err(Error::NotFound)
    ));
    db.run(|c| drafts::remove_attachments(c, &b.id, &[r.id]))
        .unwrap();
    assert_eq!(
        db.run(|c| drafts::load_attachments(c, &a.id, &[r.id]))
            .unwrap()
            .len(),
        1
    );

    // An Entwurf binden; der Entwurf listet ihn.
    let d = db
        .run(|c| drafts::insert(c, &a.id, &DraftData::default(), &ReplyMeta::default()))
        .unwrap();
    db.run(|c| drafts::bind_attachments(c, &a.id, d, &[r.id]))
        .unwrap();
    let g = db.run(|c| drafts::get(c, &a.id, d)).unwrap();
    assert_eq!(g.attachments.len(), 1);
    // Aufräumen trifft gebundene nicht.
    assert_eq!(
        db.run(|c| drafts::purge_orphans(c, i64::MAX / 2, 0))
            .unwrap(),
        0
    );
    // Im Schreibfenster entfernt: beim Speichern gelöscht.
    db.run(|c| drafts::bind_attachments(c, &a.id, d, &[]))
        .unwrap();
    assert!(
        db.run(|c| drafts::get(c, &a.id, d))
            .unwrap()
            .attachments
            .is_empty()
    );
    // Entwurf löschen nimmt seine Anhänge mit.
    let r2 = db
        .run(|c| drafts::add_attachment(c, &a.id, "x.txt", b"x"))
        .unwrap();
    db.run(|c| drafts::bind_attachments(c, &a.id, d, &[r2.id]))
        .unwrap();
    db.run(|c| drafts::delete(c, &a.id, d)).unwrap();
    assert!(
        db.run(|c| drafts::load_attachments(c, &a.id, &[r2.id]))
            .is_err()
    );
}

#[test]
fn nicht_gebundene_werden_aufgeraeumt_und_grenzen() {
    let (_t, db, a, _) = env();
    let r = db
        .run(|c| drafts::add_attachment(c, &a.id, "", b"x"))
        .unwrap();
    assert_eq!(r.name, "Anhang");
    assert_eq!(r.mime, "application/octet-stream");
    assert_eq!(
        db.run(|c| drafts::purge_orphans(c, i64::MAX / 2, 86_400))
            .unwrap(),
        1
    );
    let gross = vec![0u8; send::MAX_ATTACHMENTS + 1];
    assert!(matches!(
        db.run(|c| drafts::add_attachment(c, &a.id, "gross.bin", &gross)),
        Err(Error::InvalidInput(_))
    ));
    let viele: Vec<i64> = (0..=drafts::MAX_COMPOSE_ATTACHMENTS as i64).collect();
    assert!(
        db.run(|c| drafts::load_attachments(c, &a.id, &viele))
            .is_err()
    );
}

#[test]
fn nachricht_mit_anhaengen_multipart_mixed() {
    let (_t, db, a, _) = env();
    let r = db
        .run(|c| drafts::add_attachment(c, &a.id, "plan.txt", "Anhang äöü".as_bytes()))
        .unwrap();
    let att = db
        .run(|c| drafts::load_attachments(c, &a.id, &[r.id]))
        .unwrap();
    for html in [None, Some("<p>Hallo <b>Bob</b></p>".to_owned())] {
        let o = send::build(
            &a,
            Draft {
                to: vec!["bob@example.org".into()],
                body: "Hallo Bob".into(),
                html: html.clone(),
                attachments: att.clone(),
                ..Default::default()
            },
        )
        .unwrap();
        let raw = String::from_utf8(o.raw.clone()).unwrap();
        assert!(raw.contains("multipart/mixed"));
        assert!(raw.is_ascii(), "alle Teile 7 bit");
        assert_eq!(html.is_some(), raw.contains("multipart/alternative"));
        let v = mailkern::mime::view(&o.raw).unwrap();
        assert!(v.text.contains("Hallo"));
        let x = mailkern::mime::attachment(&o.raw, 0).unwrap();
        assert_eq!(x.name, "plan.txt");
        assert_eq!(&x.data[..], "Anhang äöü".as_bytes());
    }
}

fn kontakt(db: &VaultDb, book: &dstore::Collection, given: &str, family: &str, mails: &[&str]) {
    let raw = ical::new_contact(
        &dav::new_uid(),
        &ical::ContactInput {
            given: given.into(),
            family: family.into(),
            org: String::new(),
            emails: mails
                .iter()
                .map(|m| ical::Entry {
                    kind: ical::Kind::Other,
                    value: (*m).into(),
                })
                .collect(),
            phones: vec![],
            note: String::new(),
            keys: None,
        },
        0,
    )
    .unwrap();
    dav::create_local(db, book, &dav::new_uid(), &raw).unwrap();
}

#[test]
fn adressvorschlaege_aus_kontakten() {
    let (_t, db, _, _) = env();
    db.run(|c| dstore::set_local(c, true)).unwrap();
    let id = db
        .run(|c| dstore::list_collections(c))
        .unwrap()
        .into_iter()
        .find(|c| c.kind == "addressbook")
        .unwrap()
        .id;
    let book = db.run(|c| dstore::collection(c, id)).unwrap();
    kontakt(
        &db,
        &book,
        "Bob",
        "Beispiel",
        &["bob@example.org", "bob.privat@example.com"],
    );
    kontakt(&db, &book, "Carol", "Bobbel", &["carol@example.org"]);
    kontakt(&db, &book, "Dave", "Test", &["dave@example.org"]);

    let v = db.run(|c| dstore::suggest_addresses(c, "bob")).unwrap();
    let mails: Vec<&str> = v.iter().map(|s| s.email.as_str()).collect();
    assert!(mails.contains(&"bob@example.org") && mails.contains(&"bob.privat@example.com"));
    assert!(
        mails.contains(&"carol@example.org"),
        "Treffer am Wortanfang des Namens"
    );
    assert!(!mails.contains(&"dave@example.org"));
    assert_eq!(v[0].name, "Bob Beispiel");
    // Groß-/Kleinschreibung egal, Leereingabe und Steuerzeichen: nichts.
    assert_eq!(
        db.run(|c| dstore::suggest_addresses(c, "DAVE"))
            .unwrap()
            .len(),
        1
    );
    assert!(
        db.run(|c| dstore::suggest_addresses(c, " "))
            .unwrap()
            .is_empty()
    );
    assert!(
        db.run(|c| dstore::suggest_addresses(c, "a\u{7}"))
            .unwrap()
            .is_empty()
    );
    // Ausgeblendetes Adressbuch liefert nichts.
    db.run(|c| dstore::set_enabled(c, id, false)).unwrap();
    assert!(
        db.run(|c| dstore::suggest_addresses(c, "bob"))
            .unwrap()
            .is_empty()
    );
}
