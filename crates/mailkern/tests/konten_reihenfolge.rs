//! Konten sortieren wie Regeln (#150): nach oben/unten, gespeichert im
//! Tresor; ohne Wahl und für neue Konten nach Name. Nur synthetische Daten.

use std::sync::Arc;

use mailkern::account::{self, NewAccount, Security, Server};
use mailkern::store::{Db, VaultDb};
use tresor::{KdfParams, Vault};

fn neu(name: &str) -> NewAccount {
    let s = |h: &str| Server {
        host: h.into(),
        port: 993,
        security: Security::Tls,
    };
    NewAccount {
        name: name.into(),
        email: format!("{}@example.org", name.to_lowercase()),
        username: name.to_lowercase(),
        imap: s("imap.example.org"),
        smtp: s("smtp.example.org"),
    }
}

#[test]
fn reihenfolge() {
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
    let ids: Vec<String> = ["Carla", "Anna", "Bert"]
        .iter()
        .map(|n| db.run(|c| account::create(c, neu(n))).unwrap().id)
        .collect();
    let namen = || -> Vec<String> {
        db.run(|c| account::list(c))
            .unwrap()
            .into_iter()
            .map(|a| a.name)
            .collect()
    };
    // Ohne Wahl: nach Name.
    assert_eq!(namen(), ["Anna", "Bert", "Carla"]);
    // Carla nach oben, dann noch einmal.
    db.run(|c| account::reorder(c, &ids[0], true)).unwrap();
    assert_eq!(namen(), ["Anna", "Carla", "Bert"]);
    db.run(|c| account::reorder(c, &ids[0], true)).unwrap();
    assert_eq!(namen(), ["Carla", "Anna", "Bert"]);
    // Am Rand: nichts.
    db.run(|c| account::reorder(c, &ids[0], true)).unwrap();
    db.run(|c| account::reorder(c, &ids[2], false)).unwrap();
    assert_eq!(namen(), ["Carla", "Anna", "Bert"]);
    // Neues Konto kommt hinten dazu (auch wenn der Name vorne stünde).
    let aaron = db.run(|c| account::create(c, neu("Aaron"))).unwrap().id;
    assert_eq!(namen(), ["Carla", "Anna", "Bert", "Aaron"]);
    db.run(|c| account::reorder(c, &aaron, true)).unwrap();
    assert_eq!(namen(), ["Carla", "Anna", "Aaron", "Bert"]);
    // Gelöschtes Konto fällt heraus, der Rest bleibt in Ordnung.
    db.run(|c| account::delete(c, &ids[1])).unwrap();
    assert_eq!(namen(), ["Carla", "Aaron", "Bert"]);
    // Unbekanntes Konto.
    assert!(matches!(
        db.run(|c| account::reorder(c, "fremd", true)),
        Err(mailkern::Error::AccountNotFound)
    ));
}
