//! Feature 33: Konversationen eines Ordners über References/In-Reply-To.
//! Wurzel, Antworten auf Antworten, fehlende Nachrichten, Zyklen,
//! Selbstbezug, große Nachrichten, Nachberechnung und Kontotrennung.
//! Nur synthetische Konten und Nachrichten.

use std::sync::Arc;

use mailkern::Error;
use mailkern::account::{self, NewAccount, Security, Server};
use mailkern::mime;
use mailkern::store::{self, Db, NewMessage, RemoteFolder, SpecialUse, VaultDb};
use tresor::{KdfParams, Vault};

fn nachricht(uid: u32, kopf: &str) -> NewMessage {
    let raw = format!(
        "From: b@example.org\r\nTo: a@example.org\r\nDate: Wed, 02 Dec 2026 {:02}:00:00 +0000\r\n{kopf}\r\n\r\nText\r\n",
        uid % 24
    );
    NewMessage {
        uid,
        flags: String::new(),
        size: raw.len() as u32,
        internal_date: None,
        raw: Some(raw.into_bytes()),
        header: None,
    }
}

struct Env {
    _tmp: tempfile::TempDir,
    db: VaultDb,
    acc: String,
    folder: i64,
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
        .unwrap()
        .id;
    db.run(|c| {
        store::sync_folders(
            c,
            &acc,
            &[RemoteFolder {
                name: "INBOX".into(),
                delimiter: Some("/".into()),
                special_use: Some(SpecialUse::Inbox),
                selectable: true,
            }],
        )
    })
    .unwrap();
    let folder = db.run(|c| store::local_folders(c, &acc)).unwrap()[0].id;
    db.run(|c| store::set_uidvalidity(c, &acc, folder, 1))
        .unwrap();
    Env {
        _tmp: tmp,
        db,
        acc,
        folder,
    }
}

/// Nachricht (UID) → ID.
fn ids(e: &Env) -> std::collections::HashMap<String, i64> {
    e.db.run(|c| store::list_messages(c, &e.acc, e.folder, 0, 100))
        .unwrap()
        .into_iter()
        .map(|m| (m.subject, m.id))
        .collect()
}

fn wurzel(t: &store::Threads, id: i64) -> i64 {
    t.links
        .iter()
        .find(|(m, _)| *m == id)
        .map(|(_, r)| *r)
        .unwrap_or(id)
}

#[test]
fn gruppiert_antworten_unter_der_wurzel() {
    let e = env();
    let msgs = vec![
        nachricht(1, "Subject: wurzel\r\nMessage-ID: <r@example.org>"),
        nachricht(
            2,
            "Subject: antwort1\r\nMessage-ID: <a1@example.org>\r\nIn-Reply-To: <r@example.org>\r\nReferences: <r@example.org>",
        ),
        // Antwort auf die Antwort.
        nachricht(
            3,
            "Subject: antwort2\r\nMessage-ID: <a2@example.org>\r\nIn-Reply-To: <a1@example.org>\r\nReferences: <r@example.org> <a1@example.org>",
        ),
        // Fehlende Zwischennachricht: nächster vorhandener Bezug zählt.
        nachricht(
            4,
            "Subject: antwort3\r\nMessage-ID: <a3@example.org>\r\nIn-Reply-To: <fehlt@example.org>\r\nReferences: <r@example.org> <fehlt@example.org>",
        ),
        // Bezug nur auf Unbekanntes: eigene Konversation.
        nachricht(
            5,
            "Subject: waise\r\nMessage-ID: <w@example.org>\r\nIn-Reply-To: <weg@example.org>",
        ),
        // Selbstbezug.
        nachricht(
            6,
            "Subject: selbst\r\nMessage-ID: <s@example.org>\r\nIn-Reply-To: <s@example.org>",
        ),
        // Zyklus durch fehlerhafte Kopfzeilen.
        nachricht(
            7,
            "Subject: zyklus1\r\nMessage-ID: <c1@example.org>\r\nReferences: <c2@example.org>",
        ),
        nachricht(
            8,
            "Subject: zyklus2\r\nMessage-ID: <c2@example.org>\r\nReferences: <c1@example.org>",
        ),
        nachricht(9, "Subject: einzeln\r\nMessage-ID: <e@example.org>"),
    ];
    e.db.run(|c| store::insert_messages(c, &e.acc, e.folder, 1, msgs))
        .unwrap();
    let id = ids(&e);
    let t = e.db.run(|c| store::threads(c, &e.acc, e.folder)).unwrap();
    assert_eq!(t.pending, 0);
    let r = id["wurzel"];
    for s in ["antwort1", "antwort2", "antwort3"] {
        assert_eq!(wurzel(&t, id[s]), r, "{s}");
    }
    assert_eq!(wurzel(&t, r), r);
    for s in ["waise", "selbst", "einzeln"] {
        assert_eq!(wurzel(&t, id[s]), id[s], "{s}");
    }
    // Beide Zyklus-Nachrichten in derselben Konversation (kleinste ID).
    let z = id["zyklus1"].min(id["zyklus2"]);
    assert_eq!(wurzel(&t, id["zyklus1"]), z);
    assert_eq!(wurzel(&t, id["zyklus2"]), z);
    // Nur Nachrichten mit anderer Wurzel werden geliefert.
    assert_eq!(t.links.len(), 4);

    // Nachberechnung (ältere Nachrichten ohne Bezüge) ergibt dasselbe.
    e.db.run(|c| Ok(c.execute("UPDATE messages SET thread_refs = NULL", [])?))
        .unwrap();
    let t2 = e.db.run(|c| store::threads(c, &e.acc, e.folder)).unwrap();
    let mut a = t.links.clone();
    let mut b = t2.links.clone();
    a.sort();
    b.sort();
    assert_eq!(a, b);
}

#[test]
fn grosse_nachricht_ohne_inhalt_und_kontotrennung() {
    let e = env();
    let gross = NewMessage {
        uid: 1,
        flags: String::new(),
        size: 90_000_000,
        internal_date: None,
        raw: None,
        header: Some(b"Subject: gross\r\nMessage-ID: <g@example.org>\r\nIn-Reply-To: <r@example.org>\r\n\r\n".to_vec()),
    };
    let msgs = vec![
        gross,
        nachricht(2, "Subject: wurzel\r\nMessage-ID: <r@example.org>"),
    ];
    e.db.run(|c| store::insert_messages(c, &e.acc, e.folder, 1, msgs))
        .unwrap();
    let t = e.db.run(|c| store::threads(c, &e.acc, e.folder)).unwrap();
    // Ohne gespeicherten Inhalt keine Bezüge, aber auch kein Fehler.
    assert_eq!(t.links, vec![]);
    assert_eq!(t.pending, 0);
    // Ordner eines fremden Kontos: nicht gefunden.
    assert!(matches!(
        e.db.run(|c| store::threads(c, "fremdes-konto", e.folder)),
        Err(Error::NotFound)
    ));
    assert!(matches!(
        e.db.run(|c| store::threads(c, &e.acc, e.folder + 999)),
        Err(Error::NotFound)
    ));
}

#[test]
fn bezuege_aus_kopfzeilen() {
    let raw = b"Message-ID: <x@example.org>\r\nReferences: <r@example.org>\r\n <a@example.org> <x@example.org> <a@example.org>\r\nIn-Reply-To: <a@example.org>\r\n\r\nReferences: <nicht@example.org>\r\n";
    assert_eq!(
        mime::thread_refs(raw),
        vec!["<r@example.org>".to_string(), "<a@example.org>".to_string()]
    );
    // Höchstens 50, die jüngsten bleiben.
    let viele: Vec<String> = (0..80).map(|i| format!("<m{i}@example.org>")).collect();
    let raw = format!("References: {}\r\n\r\n", viele.join(" "));
    let r = mime::thread_refs(raw.as_bytes());
    assert_eq!(r.len(), mime::MAX_THREAD_REFS);
    assert_eq!(r.last().unwrap(), "<m79@example.org>");
    assert_eq!(r[0], "<m30@example.org>");
    // Unsinn und leere Eingaben.
    assert!(mime::thread_refs(b"").is_empty());
    assert!(mime::thread_refs(b"In-Reply-To: kein id mit leerzeichen\r\n\r\n").is_empty());
    assert!(mime::thread_refs(&[0xff; 100]).is_empty());
}
