//! Leistung bei vielen Nachrichten (#145): Die häufigen Abfragen nutzen die
//! Indizes aus Migration 22 (keine Durchläufe über alle Zeilen mit Inhalt),
//! die Ergebnisse bleiben gleich, die Tresor-Datenbank läuft im WAL-Modus.
//! Nur synthetische Daten.

use std::sync::Arc;

use mailkern::account::{self, NewAccount, Security, Server};
use mailkern::store::{self, Db, VaultDb};
use tresor::{KdfParams, Vault};

fn env(n: i64) -> (tempfile::TempDir, Arc<Vault>, String, i64) {
    let tmp = tempfile::tempdir().unwrap();
    let vault = Arc::new(
        Vault::create(
            &tmp.path().join("t"),
            &testserver::random_secret(),
            KdfParams::RECOMMENDED,
        )
        .unwrap(),
    );
    let db = VaultDb::new(vault.clone()).unwrap();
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
                    username: "a".into(),
                    imap: s("imap.example.org"),
                    smtp: s("smtp.example.org"),
                },
            )
        })
        .unwrap()
        .id;
    let folder = db
        .run(|c| {
            c.execute(
                "INSERT INTO folders (account_id, name, selectable) VALUES (?1, 'INBOX', 1)",
                [&acc],
            )?;
            let f = c.last_insert_rowid();
            let tx = c.transaction()?;
            for i in 0..n {
                let raw = format!(
                    "From: b{i}@example.org\r\nSubject: S{i}\r\nMessage-ID: <m{i}@example.org>\r\n{}\r\n\r\nText {i}\r\n",
                    if i > 0 && i % 4 == 0 {
                        format!("In-Reply-To: <m{}@example.org>", i - 1)
                    } else {
                        String::new()
                    }
                );
                tx.execute(
                    "INSERT INTO messages (account_id, folder_id, uid, flags, size, date, subject,
                         from_addr, message_id, raw, state)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?3, ?6, ?7, ?8, ?9, 'ok')",
                    rusqlite::params![
                        acc,
                        f,
                        i,
                        if i % 3 == 0 { "" } else { "\\Seen" },
                        raw.len() as i64,
                        format!("S{i}"),
                        format!("b{i}@example.org"),
                        format!("<m{i}@example.org>"),
                        raw.as_bytes()
                    ],
                )?;
            }
            tx.commit()?;
            Ok(f)
        })
        .unwrap();
    (tmp, vault, acc, folder)
}

fn plan(db: &VaultDb, sql: &str, folder: i64, acc: &str) -> String {
    db.run(|c| {
        let mut st = c.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?;
        let v = st
            .query_map(rusqlite::params![folder, acc], |r| r.get::<_, String>(3))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(v.join(" | "))
    })
    .unwrap()
}

#[test]
fn abfragen_nutzen_die_indizes() {
    let (_tmp, vault, acc, folder) = env(300);
    let db = VaultDb::new(vault).unwrap();
    for (sql, index) in [
        // Zähler gesamt/ungelesen in list_folders: nur aus dem Index.
        (
            "SELECT count(*) FROM messages m WHERE m.folder_id = ?1 AND m.account_id = ?2
             AND instr(m.flags, '\\Seen') = 0",
            "COVERING INDEX messages_folder_flags",
        ),
        // Offene Vorschauen.
        (
            "SELECT id, raw FROM messages WHERE folder_id = ?1 AND account_id = ?2
             AND preview IS NULL AND raw IS NOT NULL LIMIT 200",
            "INDEX messages_preview_open",
        ),
        // Offene Konversationsbezüge.
        (
            "SELECT count(*) FROM messages WHERE folder_id = ?1 AND account_id = ?2
             AND thread_refs IS NULL",
            "INDEX messages_threads_open",
        ),
        // Konversationsliste ohne die Zeilen mit Inhalt.
        (
            "SELECT id, message_id, thread_refs FROM messages
             WHERE folder_id = ?1 AND account_id = ?2
             ORDER BY date DESC, uid DESC LIMIT 20000",
            "COVERING INDEX messages_folder_threads",
        ),
    ] {
        let p = plan(&db, sql, folder, &acc);
        assert!(p.contains(index), "{sql}\n→ {p}");
        assert!(!p.contains("SCAN messages"), "{sql}\n→ {p}");
    }
}

#[test]
fn ergebnisse_unveraendert() {
    let (_tmp, vault, acc, folder) = env(300);
    let db = VaultDb::new(vault).unwrap();
    let f = db
        .run(|c| store::list_folders(c, &acc))
        .unwrap()
        .into_iter()
        .find(|f| f.id == folder)
        .unwrap();
    assert_eq!((f.total, f.unread), (300, 100));
    // Vorschauen werden schrittweise (je Abruf begrenzt) nachberechnet,
    // die Liste bleibt sortiert.
    let mut l = Vec::new();
    for _ in 0..20 {
        l = db
            .run(|c| store::list_messages(c, &acc, folder, 0, 50))
            .unwrap();
        if l.iter().all(|m| m.preview.starts_with("Text")) {
            break;
        }
    }
    assert_eq!(l.len(), 50);
    assert_eq!(l[0].subject, "S299");
    assert!(
        l.iter().all(|m| m.preview.starts_with("Text")),
        "{:?}",
        l[0].preview
    );
    // Konversationen: jede vierte Nachricht antwortet auf die vorige.
    let mut t = db.run(|c| store::threads(c, &acc, folder)).unwrap();
    while t.pending > 0 {
        t = db.run(|c| store::threads(c, &acc, folder)).unwrap();
    }
    assert_eq!(t.links.len(), 74);
    assert!(t.links.contains(&(5, 4)));
}

#[test]
fn wal_modus_und_aufraeumen_beim_sperren() {
    let (_tmp, vault, _acc, _folder) = env(10);
    let db = VaultDb::new(vault.clone()).unwrap();
    let (mode, sync): (String, i64) = db
        .run(|c| {
            Ok((
                c.query_row("PRAGMA journal_mode", [], |r| r.get(0))?,
                c.query_row("PRAGMA synchronous", [], |r| r.get(0))?,
            ))
        })
        .unwrap();
    assert_eq!(mode, "wal");
    assert_eq!(sync, 1, "synchronous = NORMAL");
    vault.lock();
    let mut names: Vec<String> = std::fs::read_dir(vault.dir())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| !n.starts_with('.'))
        .collect();
    names.sort();
    assert!(
        names
            .iter()
            .all(|n| !n.ends_with("-wal") && !n.ends_with("-shm")),
        "{names:?}"
    );
}
