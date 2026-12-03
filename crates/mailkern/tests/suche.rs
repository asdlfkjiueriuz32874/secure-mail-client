//! Lokale Volltextsuche: Treffer, verschlüsselte Inhalte nie im Index,
//! sichere Abfragen, Bereich, Löschen, Nachindizieren, Sperre.

use std::sync::Arc;

use mailkern::account::{self, NewAccount, Security, Server};
use mailkern::search::{self, MARK_END, MARK_START, Scope};
use mailkern::store::{self, Db, NewMessage, RemoteFolder, SpecialUse, VaultDb};
use tresor::{KdfParams, Vault};

const KANARIE: &str = "Kanariengeheimnis";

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

#[test]
fn findet_text_betreff_absender_und_wortanfang() {
    let e = env();
    let (a, f) = e.konto("alice@example.org", &["INBOX"]);
    e.ablegen(
        &a,
        f[0],
        1,
        mail(
            "Bob <bob@example.org>",
            "Angebot Frühjahr",
            "Der Zeitplan beginnt im März.",
        ),
    );
    e.ablegen(
        &a,
        f[0],
        2,
        mail("Carol <carol@example.org>", "Termin", "Dienstag um zehn"),
    );
    assert_eq!(e.suche("zeitplan", Scope::default()).len(), 1);
    assert_eq!(e.suche("Angebot", Scope::default()).len(), 1);
    assert_eq!(e.suche("carol", Scope::default()).len(), 1);
    assert_eq!(e.suche("bob@example.org", Scope::default()).len(), 1);
    // Wortanfang beim letzten Wort, Umlaute ohne Akzent.
    assert_eq!(e.suche("Zeitp", Scope::default()).len(), 1);
    assert_eq!(e.suche("marz", Scope::default()).len(), 1);
    assert_eq!(e.suche("fruhjahr", Scope::default()).len(), 1);
    // Alle Wörter müssen vorkommen.
    assert!(e.suche("Zeitplan Dienstag", Scope::default()).is_empty());
    // Ausschnitt mit Markierung, Ordnername dabei.
    let h = &e.suche("Zeitplan", Scope::default())[0];
    assert!(h.snippet.contains(MARK_START) && h.snippet.contains(MARK_END));
    assert_eq!(h.folder, "INBOX");
    assert_eq!(h.account_id, a);
}

#[test]
fn verschluesselte_inhalte_nie_im_index() {
    let e = env();
    let (a, f) = e.konto("alice@example.org", &["INBOX"]);
    e.ablegen(&a, f[0], 1, verschluesselt("Dave <dave@example.org>"));
    assert!(e.suche(KANARIE, Scope::default()).is_empty());
    assert!(e.suche("PGP MESSAGE", Scope::default()).is_empty());
    // Absender bleibt auffindbar, ohne Ausschnitt.
    let h = e.suche("dave", Scope::default());
    assert_eq!(h.len(), 1);
    assert!(h[0].row.encrypted);
    assert_eq!(h[0].snippet, "");
    // Auch der Index selbst enthält den Geheimtext nicht.
    let n: i64 =
        e.db.run(|c| {
            Ok(c.query_row(
                "SELECT count(*) FROM messages_fts WHERE body <> '' OR subject <> ''",
                [],
                |r| r.get(0),
            )?)
        })
        .unwrap();
    assert_eq!(n, 0);
}

#[test]
fn abfragesprache_aus_der_eingabe_wirkt_nicht() {
    let e = env();
    let (a, f) = e.konto("alice@example.org", &["INBOX"]);
    e.ablegen(&a, f[0], 1, mail("bob@example.org", "Hallo", "harmlos"));
    for q in [
        "\"",
        "body:harmlos",
        "harmlos OR",
        "NEAR(",
        "*",
        "(",
        "subject:",
        "a\"b",
        "^x",
        "-",
    ] {
        // Keine Fehler, keine Wirkung als Operator.
        let r = e.db.run(|c| search::search(c, q, &Scope::default()));
        assert!(r.is_ok(), "{q}");
    }
    assert!(
        e.suche("body:harmlos", Scope::default()).is_empty(),
        "Spaltenfilter wirkt nicht"
    );
    assert!(
        e.db.run(|c| search::search(c, &"x".repeat(501), &Scope::default()))
            .is_err()
    );
}

#[test]
fn bereich_konto_und_ordner() {
    let e = env();
    let (a, fa) = e.konto("alice@example.org", &["INBOX", "Archiv"]);
    let (b, fb) = e.konto("bob@example.org", &["INBOX"]);
    e.ablegen(
        &a,
        fa[0],
        1,
        mail("x@example.org", "Rechnung", "Rechnung Januar"),
    );
    e.ablegen(
        &a,
        fa[1],
        2,
        mail("x@example.org", "Rechnung", "Rechnung Februar"),
    );
    e.ablegen(
        &b,
        fb[0],
        3,
        mail("x@example.org", "Rechnung", "Rechnung März"),
    );
    assert_eq!(e.suche("Rechnung", Scope::default()).len(), 3);
    assert_eq!(
        e.suche(
            "Rechnung",
            Scope {
                account: Some(a.clone()),
                folder: None
            }
        )
        .len(),
        2
    );
    let nur = e.suche(
        "Rechnung",
        Scope {
            account: Some(a.clone()),
            folder: Some(fa[1]),
        },
    );
    assert_eq!(nur.len(), 1);
    assert_eq!(nur[0].folder_id, fa[1]);
    // Ordner eines anderen Kontos: keine Treffer.
    assert!(
        e.suche(
            "Rechnung",
            Scope {
                account: Some(a.clone()),
                folder: Some(fb[0])
            }
        )
        .is_empty()
    );
    // Ordner ohne Konto ist ungültig.
    assert!(
        e.db.run(|c| search::search(
            c,
            "Rechnung",
            &Scope {
                account: None,
                folder: Some(fa[0])
            }
        ))
        .is_err()
    );
}

#[test]
fn geloeschte_nachrichten_verschwinden_aus_dem_index() {
    let e = env();
    let (a, f) = e.konto("alice@example.org", &["INBOX"]);
    e.ablegen(&a, f[0], 7, mail("x@example.org", "Weg", "verschwindet"));
    assert_eq!(e.suche("verschwindet", Scope::default()).len(), 1);
    e.db.run(|c| store::delete_uids(c, &a, f[0], 1, &[7]))
        .unwrap();
    assert!(e.suche("verschwindet", Scope::default()).is_empty());
    // Konto löschen räumt ebenfalls auf.
    e.ablegen(&a, f[0], 8, mail("x@example.org", "Noch", "kontoweit"));
    e.db.run(|c| account::delete(c, &a)).unwrap();
    let n: i64 =
        e.db.run(|c| Ok(c.query_row("SELECT count(*) FROM messages_fts", [], |r| r.get(0))?))
            .unwrap();
    assert_eq!(n, 0);
}

#[test]
fn bestehende_nachrichten_werden_nachindiziert() {
    let e = env();
    let (a, f) = e.konto("alice@example.org", &["INBOX"]);
    for i in 0..5u32 {
        e.ablegen(
            &a,
            f[0],
            i + 1,
            mail("x@example.org", "Alt", &format!("Altbestand {i}")),
        );
    }
    // Zustand vor der Migration nachstellen.
    e.db.run(|c| {
        c.execute("DELETE FROM messages_fts", [])?;
        c.execute("UPDATE messages SET indexed = 0", [])?;
        Ok(())
    })
    .unwrap();
    assert!(e.suche("Altbestand", Scope::default()).is_empty());
    assert_eq!(e.db.run(|c| search::pending(c)).unwrap(), 5);
    assert_eq!(e.db.run(|c| search::index_pending(c, 3)).unwrap(), 3);
    assert_eq!(e.db.run(|c| search::index_pending(c, 3)).unwrap(), 2);
    assert_eq!(e.db.run(|c| search::index_pending(c, 3)).unwrap(), 0);
    assert_eq!(e.suche("Altbestand", Scope::default()).len(), 5);
}

#[test]
fn gesperrt_keine_suche() {
    let e = env();
    let (a, f) = e.konto("alice@example.org", &["INBOX"]);
    e.ablegen(&a, f[0], 1, mail("x@example.org", "S", "sperrtest"));
    e.vault.lock();
    assert!(
        e.db.run(|c| search::search(c, "sperrtest", &Scope::default()))
            .is_err()
    );
}
