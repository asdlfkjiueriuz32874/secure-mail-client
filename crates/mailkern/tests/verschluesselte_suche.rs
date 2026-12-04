//! Etappe 12: entschlüsselte Kopien verschlüsselter Nachrichten für die
//! Suche (nur bei bewusster Wahl, Entscheidung des Inhabers). Die
//! OpenPGP-Schicht ist nachgebildet; der echte Weg ist in `pgp_senden.rs`
//! (`entschluesselte_kopie_mit_echten_schluesseln`) geprüft.
//! Nur synthetische Daten.

use std::sync::Arc;

use mailkern::account::{self, NewAccount, Security, Server};
use mailkern::decrypted::{self, Plain};
use mailkern::search::{self, Scope};
use mailkern::store::{self, Db, NewMessage, RemoteFolder, SpecialUse, VaultDb};
use rusqlite::Connection;
use tresor::{KdfParams, Vault};
use zeroize::Zeroizing;

const KANARIE: &str = "Kanariengeheimnis";
const KLAR: &str = "Vertragsentwurf Kanzlei";

fn mail(from: &str, subject: &str, body: &str) -> Vec<u8> {
    format!("From: {from}\r\nTo: alice@example.org\r\nSubject: {subject}\r\nDate: Wed, 02 Dec 2026 10:00:00 +0000\r\n\r\n{body}\r\n").into_bytes()
}

fn verschluesselt(from: &str) -> Vec<u8> {
    format!("From: {from}\r\nTo: alice@example.org\r\nSubject: [...]\r\nMIME-Version: 1.0\r\nContent-Type: multipart/encrypted; protocol=\"application/pgp-encrypted\"; boundary=\"b\"\r\n\r\n--b\r\nContent-Type: application/pgp-encrypted\r\n\r\nVersion: 1\r\n--b\r\nContent-Type: application/octet-stream\r\n\r\n-----BEGIN PGP MESSAGE-----\r\n{KANARIE}\r\n-----END PGP MESSAGE-----\r\n--b--\r\n").into_bytes()
}

struct Env {
    _tmp: tempfile::TempDir,
    vault: Arc<Vault>,
    db: VaultDb,
}

impl Env {
    fn konto(&self, email: &str, ordner: &[&str]) -> (String, Vec<i64>) {
        let s = |h: &str| Server {
            host: h.into(),
            port: 993,
            security: Security::Tls,
        };
        let acc = self
            .db
            .run(|c| {
                account::create(
                    c,
                    NewAccount {
                        name: email.into(),
                        email: email.into(),
                        username: email.into(),
                        imap: s("imap.example.org"),
                        smtp: s("smtp.example.org"),
                    },
                )
            })
            .unwrap()
            .id;
        let remote: Vec<RemoteFolder> = ordner
            .iter()
            .map(|n| RemoteFolder {
                name: n.to_string(),
                delimiter: Some("/".into()),
                special_use: (*n == "INBOX").then_some(SpecialUse::Inbox),
                selectable: true,
            })
            .collect();
        self.db
            .run(|c| store::sync_folders(c, &acc, &remote))
            .unwrap();
        let ids: Vec<i64> = self
            .db
            .run(|c| store::local_folders(c, &acc))
            .unwrap()
            .into_iter()
            .map(|f| f.id)
            .collect();
        for f in &ids {
            self.db
                .run(|c| store::set_uidvalidity(c, &acc, *f, 1))
                .unwrap();
        }
        (acc, ids)
    }

    fn ablegen(&self, acc: &str, folder: i64, uid: u32, raw: Vec<u8>) {
        self.db
            .run(|c| {
                store::insert_messages(
                    c,
                    acc,
                    folder,
                    1,
                    vec![NewMessage {
                        uid,
                        flags: String::new(),
                        size: raw.len() as u32,
                        internal_date: None,
                        raw: Some(raw),
                        header: None,
                    }],
                )
            })
            .unwrap();
    }

    fn suche(&self, q: &str, scope: Scope) -> Vec<search::Hit> {
        self.db.run(|c| search::search(c, q, &scope)).unwrap()
    }
}

fn env() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let vault = Arc::new(
        Vault::create(
            &tmp.path().join("t"),
            &testserver::random_secret(),
            KdfParams::RECOMMENDED,
        )
        .unwrap(),
    );
    Env {
        db: VaultDb::new(vault.clone()).unwrap(),
        vault,
        _tmp: tmp,
    }
}

/// Nachgebildete Entschlüsselung: liefert Betreff und Text, außer für
/// Nachrichten, deren Rohtext „KAPUTT“ enthält.
fn mock(_: &Connection, _: &str, raw: &[u8]) -> mailkern::Result<Option<Plain>> {
    if raw.windows(6).any(|w| w == b"KAPUTT") {
        return Ok(None);
    }
    Ok(Some((
        Zeroizing::new("Geheimer Betreff".into()),
        Zeroizing::new(format!("{KLAR} im Anhang")),
    )))
}

fn zahl(e: &Env, sql: &str) -> i64 {
    e.db.run(|c| Ok(c.query_row(sql, [], |r| r.get(0))?))
        .unwrap()
}

#[test]
fn standard_aus_nichts_entschluesselt() {
    let e = env();
    let (a, f) = e.konto("alice@example.org", &["INBOX"]);
    e.ablegen(&a, f[0], 1, verschluesselt("Bob <bob@example.org>"));
    assert!(!e.db.run(|c| decrypted::enabled(c)).unwrap());
    assert_eq!(e.db.run(|c| decrypted::process(c, 10, mock)).unwrap(), 0);
    assert_eq!(zahl(&e, "SELECT count(*) FROM decrypted_copies"), 0);
    assert!(e.suche("Vertragsentwurf", Scope::default()).is_empty());
    assert_eq!(e.db.run(|c| decrypted::pending(c)).unwrap(), 0);
}

#[test]
fn eingeschaltet_kopie_und_suche() {
    let e = env();
    let (a, f) = e.konto("alice@example.org", &["INBOX"]);
    e.ablegen(&a, f[0], 1, verschluesselt("Bob <bob@example.org>"));
    e.ablegen(
        &a,
        f[0],
        2,
        mail("carol@example.org", "Klar", "unverschlüsselt"),
    );
    e.db.run(|c| decrypted::set_enabled(c, true)).unwrap();
    assert_eq!(e.db.run(|c| decrypted::pending(c)).unwrap(), 1);
    assert_eq!(e.db.run(|c| decrypted::process(c, 10, mock)).unwrap(), 1);
    assert_eq!(e.db.run(|c| decrypted::pending(c)).unwrap(), 0);
    // Kopie liegt im Tresor, verknüpft mit der Nachricht.
    assert_eq!(
        zahl(
            &e,
            "SELECT count(*) FROM decrypted_copies d JOIN messages m ON m.id = d.message_id WHERE m.encrypted = 1"
        ),
        1
    );
    let hits = e.suche("Vertragsentwurf", Scope::default());
    assert_eq!(hits.len(), 1);
    assert!(hits[0].row.encrypted);
    assert!(
        hits[0].snippet.is_empty(),
        "verschlüsselte Inhalte nie als Vorschau"
    );
    assert_eq!(
        e.suche("Geheimer", Scope::default()).len(),
        1,
        "Betreff aus dem verschlüsselten Teil"
    );
    // Geheimtext selbst wird nie indiziert.
    assert!(e.suche(KANARIE, Scope::default()).is_empty());
    // Zweiter Lauf: nichts mehr zu tun.
    assert_eq!(e.db.run(|c| decrypted::process(c, 10, mock)).unwrap(), 0);
}

#[test]
fn abschalten_loescht_kopien_und_index() {
    let e = env();
    let (a, f) = e.konto("alice@example.org", &["INBOX"]);
    e.ablegen(&a, f[0], 1, verschluesselt("Bob <bob@example.org>"));
    e.db.run(|c| decrypted::set_enabled(c, true)).unwrap();
    e.db.run(|c| decrypted::process(c, 10, mock)).unwrap();
    assert_eq!(e.suche("Vertragsentwurf", Scope::default()).len(), 1);
    e.db.run(|c| decrypted::set_enabled(c, false)).unwrap();
    assert_eq!(zahl(&e, "SELECT count(*) FROM decrypted_copies"), 0);
    assert!(e.suche("Vertragsentwurf", Scope::default()).is_empty());
    assert!(e.suche("Geheimer", Scope::default()).is_empty());
    // Absender bleibt suchbar (wie vorher).
    assert_eq!(e.suche("bob", Scope::default()).len(), 1);
    // Eine nachträglich eintreffende Kopie (Lauf während des Abschaltens)
    // wird nicht mehr abgelegt.
    let id = e.suche("bob", Scope::default())[0].row.id;
    assert!(
        !e.db
            .run(|c| decrypted::store_copy(c, id, "s", KLAR))
            .unwrap()
    );
    assert_eq!(zahl(&e, "SELECT count(*) FROM decrypted_copies"), 0);
}

#[test]
fn geloeschte_nachricht_nimmt_kopie_mit() {
    let e = env();
    let (a, f) = e.konto("alice@example.org", &["INBOX"]);
    e.ablegen(&a, f[0], 1, verschluesselt("Bob <bob@example.org>"));
    e.db.run(|c| decrypted::set_enabled(c, true)).unwrap();
    e.db.run(|c| decrypted::process(c, 10, mock)).unwrap();
    e.db.run(|c| store::delete_uids(c, &a, f[0], 1, &[1]))
        .unwrap();
    assert_eq!(zahl(&e, "SELECT count(*) FROM decrypted_copies"), 0);
    assert!(e.suche("Vertragsentwurf", Scope::default()).is_empty());
}

#[test]
fn nicht_entschluesselbar_und_neuer_versuch() {
    let e = env();
    let (a, f) = e.konto("alice@example.org", &["INBOX"]);
    let mut raw = verschluesselt("Bob <bob@example.org>");
    raw.extend_from_slice(b"KAPUTT");
    e.ablegen(&a, f[0], 1, raw);
    e.db.run(|c| decrypted::set_enabled(c, true)).unwrap();
    assert_eq!(e.db.run(|c| decrypted::process(c, 10, mock)).unwrap(), 1);
    assert_eq!(
        zahl(&e, "SELECT count(*) FROM messages WHERE decrypt_state = 2"),
        1
    );
    assert_eq!(
        e.db.run(|c| decrypted::process(c, 10, mock)).unwrap(),
        0,
        "kein Dauerversuch"
    );
    e.db.run(|c| decrypted::retry_failed(c)).unwrap();
    assert_eq!(
        e.db.run(|c| decrypted::pending(c)).unwrap(),
        1,
        "nach Schlüsselimport erneut"
    );
}

#[test]
fn unverschluesselte_nie_als_kopie() {
    let e = env();
    let (a, f) = e.konto("alice@example.org", &["INBOX"]);
    e.ablegen(&a, f[0], 1, mail("carol@example.org", "Klar", "Text"));
    e.db.run(|c| decrypted::set_enabled(c, true)).unwrap();
    let id = e.suche("carol", Scope::default())[0].row.id;
    assert!(
        !e.db
            .run(|c| decrypted::store_copy(c, id, "x", "y"))
            .unwrap()
    );
    assert_eq!(zahl(&e, "SELECT count(*) FROM decrypted_copies"), 0);
}

#[test]
fn sperre_bricht_ab() {
    let e = env();
    let (a, f) = e.konto("alice@example.org", &["INBOX"]);
    e.ablegen(&a, f[0], 1, verschluesselt("Bob <bob@example.org>"));
    e.db.run(|c| decrypted::set_enabled(c, true)).unwrap();
    e.vault.lock();
    assert!(e.db.run(|c| decrypted::process(c, 10, mock)).is_err());
}
