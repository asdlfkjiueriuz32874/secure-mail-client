//! Etappe 16: Sicherung und Wiederherstellung (getrennt verschlüsselt,
//! eigenes Wiederherstellungsgeheimnis, Sendeaufträge bleiben angehalten).
//! Nur synthetische Daten; Schlüssel und Passwörter entstehen je Testlauf.

use std::sync::Arc;

use mailkern::Error;
use mailkern::account::{self, NewAccount, Security, Server};
use mailkern::backup;
use mailkern::dav::{self, ical, store as dstore};
use mailkern::drafts::{self, DraftData, ReplyMeta};
use mailkern::openpgp::keystore;
use mailkern::send::{self, Outgoing, Status};
use mailkern::store::{Db, VaultDb};
use sequoia_openpgp::cert::prelude::*;
use sequoia_openpgp::serialize::SerializeInto;
use tresor::{KdfParams, Vault};

const NOW: i64 = 1_796_893_200;

fn tresor() -> (tempfile::TempDir, VaultDb) {
    let tmp = tempfile::tempdir().unwrap();
    let vault = Arc::new(
        Vault::create(
            &tmp.path().join("t"),
            &testserver::random_secret(),
            KdfParams::RECOMMENDED,
        )
        .unwrap(),
    );
    (tmp, VaultDb::new(vault).unwrap())
}

fn konto(db: &VaultDb, email: &str) -> account::Account {
    let s = |h: &str| Server {
        host: h.into(),
        port: 993,
        security: Security::Tls,
    };
    db.run(|c| {
        account::create(
            c,
            NewAccount {
                name: "Alice".into(),
                email: email.into(),
                username: email.into(),
                imap: s("imap.example.org"),
                smtp: s("smtp.example.org"),
            },
        )
    })
    .unwrap()
}

fn schluessel(uid: &str) -> Cert {
    CertBuilder::general_purpose(Some(uid))
        .generate()
        .unwrap()
        .0
}

/// Tresor mit allem, was gesichert werden soll.
fn befuellt() -> (tempfile::TempDir, VaultDb, account::Account) {
    let (t, db) = tresor();
    let a = konto(&db, "alice@example.org");
    db.run(|c| account::set_signature(c, &a.id, "Gruß, Alice"))
        .unwrap();
    let eigen = schluessel("Alice <alice@example.org>");
    let fremd = schluessel("Bob <bob@example.org>");
    db.run(|c| {
        keystore::import(c, &eigen.as_tsk().to_vec().unwrap(), None, Some(&a.id))?;
        keystore::import(c, &fremd.to_vec().unwrap(), None, None)
    })
    .unwrap();
    let draft = db
        .run(|c| {
            drafts::insert(
                c,
                &a.id,
                &DraftData {
                    to: "bob@example.org".into(),
                    subject: "Vertraulicher Entwurf".into(),
                    body: "Geheimer Entwurfstext".into(),
                    encrypt: true,
                    sign: true,
                    ..Default::default()
                },
                &ReplyMeta::default(),
            )
        })
        .unwrap();
    let att = db
        .run(|c| drafts::add_attachment(c, &a.id, "Plan.pdf", b"%PDF-1.4 Plan"))
        .unwrap();
    db.run(|c| drafts::bind_attachments(c, &a.id, draft, &[att.id]))
        .unwrap();
    db.run(|c| {
        send::enqueue(
            c,
            &a.id,
            &Outgoing {
                raw: b"Subject: Wartend\r\n\r\nWartender Text\r\n".to_vec(),
                env_from: "alice@example.org".into(),
                env_to: vec!["bob@example.org".into()],
                subject: "Wartend".into(),
                store_copy: true,
            },
        )
    })
    .unwrap();

    // Kalender nur auf diesem Gerät mit einem Termin.
    db.run(|c| dstore::set_local(c, true)).unwrap();
    let cal = db
        .run(|c| {
            let all = dstore::list_collections(c)?;
            let id = all
                .iter()
                .find(|x| x.local && x.kind == "calendar")
                .unwrap()
                .id;
            dstore::collection(c, id)
        })
        .unwrap();
    let ev = ical::new_event(
        "u1@secure-mail-client",
        &ical::EventInput {
            summary: "Zahnarzt".into(),
            location: String::new(),
            description: String::new(),
            timing: ical::Timing::Timed {
                start: NOW,
                end: NOW + 3600,
            },
        },
        0,
    )
    .unwrap();
    dav::create_local(&db, &cal, "u1", &ev).unwrap();

    // DAV-Konto mit Server: ein vorgemerkter und ein abgeglichener Eintrag.
    db.run(|c| {
        let acc = dstore::create_account(c, "Arbeit", "https://dav.example.org/", "alice")?;
        c.execute(
            "INSERT INTO dav_collections (account_id, kind, href, name) VALUES (?1, 'calendar', '/cal/', 'Team')",
            [&acc.id],
        )?;
        let coll = c.last_insert_rowid();
        c.execute(
            "INSERT INTO dav_items (collection_id, href, etag, raw, title, pending)
             VALUES (?1, '/cal/a.ics', '\"1\"', 'BEGIN:VCALENDAR', 'Vorgemerkt', 'update'),
                    (?1, '/cal/b.ics', '\"2\"', 'BEGIN:VCALENDAR', 'Abgeglichen', NULL)",
            [coll],
        )?;
        Ok(())
    })
    .unwrap();
    (t, db, a)
}

#[test]
fn ohne_geheimnis_keine_sicherung() {
    let (_t, db, _a) = befuellt();
    assert!(!db.run(|c| backup::has_secret(c)).unwrap());
    assert!(matches!(
        db.run(|c| backup::create(c, NOW)),
        Err(Error::InvalidInput(_))
    ));
}

#[test]
fn sichern_zuruecksetzen_wiederherstellen() {
    let (_t, db, alt) = befuellt();
    let secret = db.run(|c| backup::new_secret(c)).unwrap();
    assert!(db.run(|c| backup::has_secret(c)).unwrap());
    let (file, inhalt) = db.run(|c| backup::create(c, NOW)).unwrap();
    assert_eq!(db.run(|c| backup::last_backup(c)).unwrap(), Some(NOW));
    assert_eq!(
        inhalt,
        backup::Contents {
            accounts: 1,
            keys: 2,
            drafts: 1,
            attachments: 1,
            outbox: 1,
            dav_items: 2, // lokaler Termin und vorgemerkter Eintrag
            skipped: 0,
        }
    );
    for klartext in [
        &b"Geheimer Entwurfstext"[..],
        b"Wartender Text",
        b"%PDF-1.4",
        b"alice@example.org",
        b"Zahnarzt",
    ] {
        assert!(
            !file.windows(klartext.len()).any(|w| w == klartext),
            "kein Klartext in der Sicherung"
        );
    }

    // Neuer, leerer Tresor (wie nach „Passwort vergessen“).
    let (_t2, neu) = tresor();
    let r = neu
        .run(|c| backup::restore(c, &secret, &file, NOW))
        .unwrap();
    assert_eq!(r, inhalt);
    let konten = neu.run(|c| account::list(c)).unwrap();
    assert_eq!(konten.len(), 1);
    let k = &konten[0];
    assert_eq!(k.email, "alice@example.org");
    assert_eq!(
        k.id, alt.id,
        "gleiche Kennung: Schlüsselbund-Einträge passen wieder"
    );
    assert_eq!(
        neu.run(|c| account::signature(c, &k.id)).unwrap(),
        "Gruß, Alice"
    );
    // Privater Schlüssel gehört wieder zum Konto.
    let keys = neu.run(|c| keystore::list(c)).unwrap();
    assert_eq!(keys.len(), 2);
    assert!(
        keys.iter()
            .any(|x| x.secret && x.account_id.as_deref() == Some(k.id.as_str()))
    );
    // Entwurf mit Anhang.
    let ds = neu.run(|c| drafts::list(c, &k.id)).unwrap();
    assert_eq!(ds.len(), 1);
    let d = neu.run(|c| drafts::get(c, &k.id, ds[0].id)).unwrap();
    assert_eq!(d.data.body, "Geheimer Entwurfstext");
    assert_eq!(d.attachments.len(), 1);
    assert_eq!(d.attachments[0].name, "Plan.pdf");
    // Sendeauftrag bleibt angehalten: nicht in der Warteschlange.
    let out = neu.run(|c| send::list(c, &k.id)).unwrap();
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].status, Status::Unclear);
    assert_eq!(out[0].error.as_deref(), Some(backup::RESTORED_NOTE));
    assert!(neu.run(|c| send::queued(c, &k.id)).unwrap().is_empty());
    // Erst nach ausdrücklicher Bestätigung wieder in der Warteschlange.
    neu.run(|c| send::requeue(c, &k.id, out[0].id)).unwrap();
    assert_eq!(neu.run(|c| send::queued(c, &k.id)).unwrap().len(), 1);
    // Lokaler Kalender und vorgemerkter Eintrag sind zurück, der bereits
    // abgeglichene Eintrag kommt beim nächsten Abgleich vom Server.
    let titel: Vec<(String, Option<String>)> = neu
        .run(|c| {
            let mut st = c.prepare("SELECT title, pending FROM dav_items ORDER BY title")?;
            let v = st
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(v)
        })
        .unwrap();
    assert_eq!(
        titel,
        vec![
            ("Vorgemerkt".to_string(), Some("update".to_string())),
            ("Zahnarzt".to_string(), None)
        ]
    );
    assert!(neu.run(|c| dstore::local_active(c)).unwrap());

    // Zweites Wiederherstellen legt nichts doppelt an.
    let r2 = neu
        .run(|c| backup::restore(c, &secret, &file, NOW))
        .unwrap();
    assert_eq!(
        (r2.accounts, r2.keys, r2.drafts, r2.outbox, r2.dav_items),
        (0, 0, 0, 0, 0)
    );
    assert!(r2.skipped >= 6);
    assert_eq!(neu.run(|c| drafts::list(c, &k.id)).unwrap().len(), 1);
    assert_eq!(neu.run(|c| send::list(c, &k.id)).unwrap().len(), 1);
}

#[test]
fn vorhandenes_konto_wird_zugeordnet() {
    let (_t, db, _a) = befuellt();
    let secret = db.run(|c| backup::new_secret(c)).unwrap();
    let (file, _) = db.run(|c| backup::create(c, NOW)).unwrap();
    // Nach dem Zurücksetzen wurde das Konto schon neu eingerichtet.
    let (_t2, neu) = tresor();
    let k = konto(&neu, "Alice@Example.org");
    let r = neu
        .run(|c| backup::restore(c, &secret, &file, NOW))
        .unwrap();
    assert_eq!(r.accounts, 0);
    assert_eq!(neu.run(|c| account::list(c)).unwrap().len(), 1);
    assert_eq!(neu.run(|c| drafts::list(c, &k.id)).unwrap().len(), 1);
}

#[test]
fn falsches_geheimnis_und_veraenderte_datei() {
    let (_t, db, _a) = befuellt();
    let secret = db.run(|c| backup::new_secret(c)).unwrap();
    let (file, _) = db.run(|c| backup::create(c, NOW)).unwrap();
    let (_t2, neu) = tresor();
    let leer = |db: &VaultDb| db.run(|c| account::list(c)).unwrap().is_empty();

    let anderes = tresor::backup::new_secret().unwrap();
    assert!(matches!(
        neu.run(|c| backup::restore(c, &anderes, &file, NOW)),
        Err(Error::BackupSecret)
    ));
    let mut bad = file.clone();
    let mitte = bad.len() / 2;
    bad[mitte] ^= 0x40;
    assert!(matches!(
        neu.run(|c| backup::restore(c, &secret, &bad, NOW)),
        Err(Error::BackupSecret)
    ));
    assert!(matches!(
        neu.run(|c| backup::restore(c, &secret, b"keine Sicherung", NOW)),
        Err(Error::BackupFormat)
    ));
    assert!(matches!(
        neu.run(|c| backup::restore(c, "zu kurz", &file, NOW)),
        Err(Error::InvalidInput(_))
    ));
    assert!(leer(&neu), "nichts übernommen");

    // Gültig verschlüsselt, aber unsinniger Inhalt: abgelehnt, nichts übernommen.
    for inhalt in [
        &b"\x05\x00\x00\x00{}"[..],
        b"\xff\xff\xff\x7f{}",
        b"\x02\x00\x00\x00{}",
    ] {
        let f = tresor::backup::seal(&secret, inhalt).unwrap();
        assert!(matches!(
            neu.run(|c| backup::restore(c, &secret, &f, NOW)),
            Err(Error::BackupFormat)
        ));
    }
    assert!(leer(&neu));
}

#[test]
fn neues_geheimnis_alte_sicherung_bleibt_lesbar() {
    let (_t, db, _a) = befuellt();
    let alt = db.run(|c| backup::new_secret(c)).unwrap();
    let (file, _) = db.run(|c| backup::create(c, NOW)).unwrap();
    let neu_s = db.run(|c| backup::new_secret(c)).unwrap();
    assert_ne!(*alt, *neu_s);
    let (file2, _) = db.run(|c| backup::create(c, NOW)).unwrap();
    let (_t2, ziel) = tresor();
    assert!(matches!(
        ziel.run(|c| backup::restore(c, &alt, &file2, NOW)),
        Err(Error::BackupSecret)
    ));
    ziel.run(|c| backup::restore(c, &alt, &file, NOW)).unwrap();
}

#[test]
fn dateiname_mit_datum() {
    assert_eq!(
        backup::file_name(NOW, &jiff::tz::TimeZone::UTC),
        "Sicherung-2026-12-10.smcsicherung"
    );
}
