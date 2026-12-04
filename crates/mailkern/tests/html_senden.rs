//! Etappe 11: HTML-Nachrichten aus dem Editor. Bereinigung im Kern
//! (Allowlist), `multipart/alternative` mit Textfassung, HTML-Entwürfe.
//! Nur synthetische Daten.

use std::sync::Arc;

use mailkern::Error;
use mailkern::account::{self, NewAccount, Security, Server};
use mailkern::drafts::{self, DraftData, ReplyMeta};
use mailkern::send::{self, CalendarPart, Draft};
use mailkern::store::{Db, VaultDb};
use mailkern::{html, mime};
use tresor::{KdfParams, Vault};

fn env() -> (tempfile::TempDir, VaultDb, account::Account) {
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
                    name: "Alice".into(),
                    email: "alice@example.org".into(),
                    username: "alice".into(),
                    imap: s("imap.example.org"),
                    smtp: s("smtp.example.org"),
                },
            )
        })
        .unwrap();
    (tmp, db, acc)
}

const BOESE: &str = r#"<h2>Plan</h2><p onclick="x()">Hallo <em>Bob</em></p>
<img src="https://tracker.example.org/p.gif"><script>alert(1)</script>
<a href="javascript:alert(2)">j</a> <a href="https://example.org/">Seite</a>"#;

#[test]
fn html_als_alternative_mit_textfassung() {
    let (_t, _db, acc) = env();
    let o = send::build(
        &acc,
        Draft {
            to: vec!["bob@example.org".into()],
            subject: "HTML".into(),
            // Die Textfassung der Oberfläche wird ersetzt.
            body: "abweichender Text der Oberfläche".into(),
            html: Some(BOESE.into()),
            ..Default::default()
        },
    )
    .unwrap();
    let raw = String::from_utf8(o.raw.clone()).unwrap();
    assert!(raw.contains("multipart/alternative"));
    assert!(raw.contains("Content-Type: text/plain; charset=utf-8"));
    assert!(raw.contains("Content-Type: text/html; charset=utf-8"));
    assert!(raw.is_ascii(), "alle Teile 7 bit (quoted-printable)");
    for bad in [
        "onclick",
        "<script",
        "tracker",
        "javascript:",
        "abweichender Text",
    ] {
        assert!(!raw.contains(bad), "{bad}");
    }
    let v = mime::view(&o.raw).unwrap();
    assert!(!v.from_html, "Textteil vorhanden, wird angezeigt");
    assert!(v.text.contains("Plan"));
    assert!(v.text.contains("Hallo Bob"));
    assert!(v.text.contains("Seite <https://example.org/>"));
    // Die HTML-Fassung steht beim Empfang als Anhang bereit (nicht angezeigt).
    assert!(
        v.attachments
            .iter()
            .any(|a| a.name == mime::HTML_ATTACHMENT_NAME)
    );
}

#[test]
fn ohne_html_wie_bisher() {
    let (_t, _db, acc) = env();
    let o = send::build(
        &acc,
        Draft {
            to: vec!["bob@example.org".into()],
            body: "Nur Text".into(),
            ..Default::default()
        },
    )
    .unwrap();
    let raw = String::from_utf8(o.raw).unwrap();
    assert!(raw.contains("Content-Type: text/plain"));
    assert!(!raw.contains("multipart"));
}

#[test]
fn html_und_kalenderteil_nicht_zusammen() {
    let (_t, _db, acc) = env();
    let r = send::build(
        &acc,
        Draft {
            to: vec!["bob@example.org".into()],
            html: Some("<p>x</p>".into()),
            calendar: Some(CalendarPart {
                method: "REPLY",
                data: "BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n".into(),
            }),
            ..Default::default()
        },
    );
    assert!(matches!(r, Err(Error::InvalidInput(_))));
}

#[test]
fn zu_grosses_html_abgelehnt() {
    let (_t, _db, acc) = env();
    let r = send::build(
        &acc,
        Draft {
            to: vec!["bob@example.org".into()],
            html: Some("a".repeat(send::MAX_BODY + 1)),
            ..Default::default()
        },
    );
    assert!(matches!(r, Err(Error::InvalidInput(_))));
}

#[test]
fn html_entwurf_bereinigt_im_tresor() {
    let (_t, db, acc) = env();
    let id = db
        .run(|c| {
            drafts::insert(
                c,
                &acc.id,
                &DraftData {
                    body: "Hallo".into(),
                    html: Some(BOESE.into()),
                    ..Default::default()
                },
                &ReplyMeta::default(),
            )
        })
        .unwrap();
    let d = db.run(|c| drafts::get(c, &acc.id, id)).unwrap();
    let h = d.data.html.unwrap();
    assert!(h.contains("<em>Bob</em>"));
    assert!(!h.contains("<script") && !h.contains("onclick") && !h.contains("<img"));
    // Zurück auf „Nur Text“.
    db.run(|c| {
        drafts::update(
            c,
            &acc.id,
            id,
            &DraftData {
                body: "Hallo".into(),
                ..Default::default()
            },
        )
    })
    .unwrap();
    assert!(
        db.run(|c| drafts::get(c, &acc.id, id))
            .unwrap()
            .data
            .html
            .is_none()
    );
}

#[test]
fn robust_gegen_zufaellige_eingaben() {
    let teile = [
        "<p>",
        "</p>",
        "<blockquote>",
        "</blockquote>",
        "<ol start=\"9\">",
        "<li>",
        "</li>",
        "</ol>",
        "<a href=\"https://example.org/\">",
        "</a>",
        "&amp;",
        "&#x110000;",
        "&#0;",
        "<br>",
        "text",
        " ",
        "<",
        ">",
        "\"",
        "<script>",
        "</script>",
        "<pre>",
        "</pre>",
        "\u{202e}",
        "<h1>",
        "</h1>",
        "&",
    ];
    let mut seed = 0x2545_f491_4f6c_dd1d_u64;
    for _ in 0..3000 {
        let mut s = String::new();
        for _ in 0..(seed % 40) {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            s.push_str(teile[(seed % teile.len() as u64) as usize]);
        }
        let clean = html::sanitize(&s).unwrap();
        assert!(!clean.contains("<script"));
        let _ = html::to_text(&clean);
        // Auch unbereinigt darf die Textfassung nicht abstürzen.
        let _ = html::to_text(&s);
    }
}
