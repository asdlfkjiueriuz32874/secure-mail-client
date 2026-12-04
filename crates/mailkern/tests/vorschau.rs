//! Vorschauzeile der Nachrichtenliste: aus dem Text, nie aus verschlüsselten
//! Inhalten; ältere Nachrichten werden beim Anzeigen nachberechnet.

use std::sync::Arc;

use mailkern::account::{self, NewAccount, Security, Server};
use mailkern::store::{self, Db, NewMessage, RemoteFolder, SpecialUse, VaultDb};
use tresor::{KdfParams, Vault};

fn nachricht(uid: u32, raw: &[u8]) -> NewMessage {
    NewMessage {
        uid,
        flags: String::new(),
        size: raw.len() as u32,
        internal_date: None,
        raw: Some(raw.to_vec()),
        header: None,
    }
}

#[test]
fn vorschau_gespeichert_verschluesselt_leer_und_nachberechnet() {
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
    let acc = db
        .run(|c| {
            account::create(
                c,
                NewAccount {
                    name: "A".into(),
                    email: "a@example.org".into(),
                    username: "a@example.org".into(),
                    imap: s("imap.example.org"),
                    smtp: s("smtp.example.org"),
                },
            )
        })
        .unwrap();
    db.run(|c| {
        store::sync_folders(
            c,
            &acc.id,
            &[RemoteFolder {
                name: "INBOX".into(),
                delimiter: Some("/".into()),
                special_use: Some(SpecialUse::Inbox),
                selectable: true,
            }],
        )
    })
    .unwrap();
    let f = db.run(|c| store::local_folders(c, &acc.id)).unwrap()[0].id;
    db.run(|c| store::set_uidvalidity(c, &acc.id, f, 1))
        .unwrap();
    let klar = b"From: b@example.org\r\nSubject: Klar\r\nDate: Wed, 02 Dec 2026 10:00:00 +0000\r\n\r\nHallo Alice,\r\nheute um zehn.\r\n";
    let geheim = b"From: b@example.org\r\nSubject: [...]\r\nDate: Wed, 02 Dec 2026 09:00:00 +0000\r\nMIME-Version: 1.0\r\nContent-Type: multipart/encrypted; protocol=\"application/pgp-encrypted\"; boundary=\"b\"\r\n\r\n--b\r\nContent-Type: application/pgp-encrypted\r\n\r\nVersion: 1\r\n--b\r\nContent-Type: application/octet-stream\r\n\r\n-----BEGIN PGP MESSAGE-----\r\nKANARIE\r\n-----END PGP MESSAGE-----\r\n--b--\r\n";
    db.run(|c| {
        store::insert_messages(
            c,
            &acc.id,
            f,
            1,
            vec![nachricht(1, klar), nachricht(2, geheim)],
        )
    })
    .unwrap();

    let liste = db
        .run(|c| store::list_messages(c, &acc.id, f, 0, 10))
        .unwrap();
    assert_eq!(liste[0].preview, "Hallo Alice, heute um zehn.");
    assert!(!liste[0].encrypted);
    assert_eq!(liste[1].preview, "");
    assert!(liste[1].encrypted);

    // Ältere Nachrichten ohne Vorschau werden beim Anzeigen nachberechnet.
    db.run(|c| Ok(c.execute("UPDATE messages SET preview = NULL, encrypted = 0", [])?))
        .unwrap();
    let liste = db
        .run(|c| store::list_messages(c, &acc.id, f, 0, 10))
        .unwrap();
    assert_eq!(liste[0].preview, "Hallo Alice, heute um zehn.");
    assert!(liste[1].encrypted);
    assert!(!liste.iter().any(|m| m.preview.contains("KANARIE")));

    // Ordner kennen ihren Hierarchie-Trenner (für Unterordner).
    let ordner = db.run(|c| store::list_folders(c, &acc.id)).unwrap();
    assert_eq!(ordner[0].delimiter.as_deref(), Some("/"));
}
