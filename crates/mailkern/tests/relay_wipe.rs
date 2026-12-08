//! Remote-Wipe (`smc-config.v2`, Feature 40, #139): Prüfung der Anweisung,
//! Ziele je Umfang, Bereinigung der Zuordnungen, Protokoll. Nur
//! synthetische Daten.

use std::sync::Arc;

use mailkern::account::{self, NewAccount, Security, Server};
use mailkern::autoconfig::{self, Fetched, Managed, WipeRecord, WipeScope};
use mailkern::dav::store as dstore;
use mailkern::store::{Db, VaultDb};
use tresor::{KdfParams, Vault};

fn db() -> (tempfile::TempDir, VaultDb) {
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

fn new_account(name: &str) -> NewAccount {
    NewAccount {
        name: name.into(),
        email: format!("{}@example.org", name.to_lowercase()),
        username: name.to_lowercase(),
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
    }
}

#[test]
fn wipe_anweisung_wird_streng_geprueft() {
    for (doc, scope) in [
        (
            r#"{"version":2,"wipe":{"scope":"managed"}}"#,
            WipeScope::Managed,
        ),
        (r#"{"version":2,"wipe":{"scope":"all"}}"#, WipeScope::All),
        (r#" {"wipe":{"scope":"all"},"version":2} "#, WipeScope::All),
    ] {
        match autoconfig::parse_any(doc.as_bytes()) {
            Ok(Fetched::Wipe(s)) => assert_eq!(s, scope, "{doc}"),
            other => panic!("{doc}: {other:?}"),
        }
    }
    // Alles andere löscht nichts.
    for doc in [
        r#"{"version":2,"wipe":{"scope":"ALL"}}"#,
        r#"{"version":2,"wipe":{"scope":"alles"}}"#,
        r#"{"version":2,"wipe":{"scope":""}}"#,
        r#"{"version":2,"wipe":{}}"#,
        r#"{"version":2,"wipe":{"scope":"all","extra":1}}"#,
        r#"{"version":2,"wipe":{"scope":"all"},"accounts":[]}"#,
        r#"{"version":2}"#,
        r#"{"version":3,"wipe":{"scope":"all"}}"#,
        r#"{"version":1,"wipe":{"scope":"all"}}"#,
        r#"{"wipe":{"scope":"all"}}"#,
        r#"{"version":"2","wipe":{"scope":"all"}}"#,
        r#"{"version":2,"wipe":"all"}"#,
        r#"[{"version":2,"wipe":{"scope":"all"}}]"#,
        "",
        "null",
    ] {
        assert!(
            !matches!(autoconfig::parse_any(doc.as_bytes()), Ok(Fetched::Wipe(_))),
            "angenommen: {doc}"
        );
    }
    let gross = format!(
        r#"{{"version":2,"wipe":{{"scope":"all"}}}}{}"#,
        " ".repeat(256 * 1024)
    );
    assert!(autoconfig::parse_any(gross.as_bytes()).is_err());
    // Version 1 bleibt eine Config.
    let v1 = r#"{"version":1,"dav":[{"id":"d","name":"D","url":"https://dav.example.org/","username":"a","password":"p"}]}"#;
    assert!(matches!(
        autoconfig::parse_any(v1.as_bytes()),
        Ok(Fetched::Config(c)) if c.dav.len() == 1
    ));
    // Die bisherige Config-Prüfung nimmt keine Wipe-Anweisung an.
    assert!(autoconfig::parse(br#"{"version":2,"wipe":{"scope":"all"}}"#).is_err());
}

#[test]
fn ziele_je_umfang_und_bereinigung() {
    let (_tmp, db) = db();
    let (verwaltet, manuell, dav_v, dav_m) = db
        .run(|c| {
            let v = account::create(c, new_account("Verwaltet"))?;
            let m = account::create(c, new_account("Manuell"))?;
            let dv = dstore::create_account(c, "Relay-Kalender", "https://dav.example.org/", "a")?;
            let dm =
                dstore::create_account(c, "Eigener Kalender", "https://dav.example.com/", "b")?;
            Ok((v.id, m.id, dv.id, dm.id))
        })
        .unwrap();
    let mut m = Managed::default();
    m.accounts.insert("alice-mail".into(), verwaltet.clone());
    m.accounts.insert("weg-mail".into(), "gibt-es-nicht".into());
    m.dav.insert("alice-dav".into(), dav_v.clone());
    db.run(|c| autoconfig::save_managed(c, &m)).unwrap();

    let t = db
        .run(|c| autoconfig::wipe_targets(c, WipeScope::Managed))
        .unwrap();
    assert_eq!(t.accounts, std::slice::from_ref(&verwaltet));
    assert_eq!(t.dav, std::slice::from_ref(&dav_v));

    let mut all = db
        .run(|c| autoconfig::wipe_targets(c, WipeScope::All))
        .unwrap();
    all.accounts.sort();
    all.dav.sort();
    let mut want_acc = vec![verwaltet.clone(), manuell.clone()];
    want_acc.sort();
    let mut want_dav = vec![dav_v.clone(), dav_m.clone()];
    want_dav.sort();
    assert_eq!(all.accounts, want_acc);
    assert_eq!(all.dav, want_dav);

    // Nach dem Löschen der verwalteten Konten: Zuordnungen weg, manuelle
    // Konten bleiben, ein zweiter Wipe findet nichts mehr.
    db.run(|c| {
        account::delete(c, &verwaltet)?;
        dstore::delete_account(c, &dav_v)
    })
    .unwrap();
    assert_eq!(db.run(|c| autoconfig::prune_managed(c)).unwrap(), 3);
    assert_eq!(
        db.run(|c| autoconfig::managed(c)).unwrap(),
        Managed::default()
    );
    assert_eq!(
        db.run(|c| autoconfig::wipe_targets(c, WipeScope::Managed))
            .unwrap(),
        autoconfig::WipeTargets::default()
    );
    assert!(db.run(|c| account::get(c, &manuell)).is_ok());
    assert!(db.run(|c| dstore::get_account(c, &dav_m)).is_ok());
    assert_eq!(db.run(|c| autoconfig::prune_managed(c)).unwrap(), 0);
}

#[test]
fn wipe_protokoll() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("cfg").join("fernloeschung.json");
    assert!(autoconfig::wipe_log(&path).is_empty());
    for i in 0..25 {
        autoconfig::append_wipe_log(
            &path,
            WipeRecord {
                at: 1_800_000_000 + i,
                scope: if i % 2 == 0 {
                    WipeScope::Managed
                } else {
                    WipeScope::All
                },
                accounts: 2,
                dav: 1,
                failed: 0,
            },
        )
        .unwrap();
    }
    let log = autoconfig::wipe_log(&path);
    assert_eq!(log.len(), autoconfig::WIPE_LOG_MAX);
    assert_eq!(log[0].at, 1_800_000_024);
    assert_eq!(log[0].scope, WipeScope::Managed);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains(r#""scope": "managed""#), "{text}");
    // Kaputt oder zu groß: leer, kein Fehler.
    std::fs::write(&path, b"{kaputt").unwrap();
    assert!(autoconfig::wipe_log(&path).is_empty());
    std::fs::write(&path, vec![b' '; 20 * 1024]).unwrap();
    assert!(autoconfig::wipe_log(&path).is_empty());
}
