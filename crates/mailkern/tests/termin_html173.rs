//! #173: Notiz eines Termins immer als HTML. Text wird maskiert und mit
//! nummerierten Web-Adressen dargestellt; eine HTML-Fassung (`X-ALT-DESC`)
//! läuft durch dieselbe Bereinigung wie Mails. Die Nummern im Dokument
//! entsprechen der Linkliste der Ansicht (`EventView::links`), über die
//! `dav_open_link` öffnet. Nur synthetische Daten.

use std::sync::Arc;

use mailkern::dav::ical::{self, EventInput, Timing};
use mailkern::dav::store;
use mailkern::dav::{self, ItemView};
use mailkern::store::{Db, VaultDb};
use tresor::{KdfParams, Vault};

fn termin(extra: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Test//DE\r\nBEGIN:VEVENT\r\n\
         UID:h173@example.org\r\nDTSTAMP:20261201T080000Z\r\n\
         DTSTART:20261222T090000Z\r\nDTEND:20261222T100000Z\r\nSUMMARY:Abstimmung\r\n\
         {extra}END:VEVENT\r\nEND:VCALENDAR\r\n"
    )
}

#[test]
fn text_wird_maskiert_und_links_nummeriert() {
    let raw = termin(
        "DESCRIPTION:Einwahl: https://meet.example.org/raum?id=7\\nUnterlagen <script>alert(1)</script> \
         unter www.example.com/doku.\\nNochmal https://meet.example.org/raum?id=7 & mehr\r\n",
    );
    let d = dav::event_description(&raw).unwrap().unwrap();
    assert_eq!(
        d.links,
        [
            "https://meet.example.org/raum?id=7",
            "https://www.example.com/doku"
        ]
    );
    assert!(!d.html.contains("<script>"));
    assert!(d.html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
    assert!(d.html.contains("&amp; mehr"));
    // Beide Vorkommen des ersten Links tragen [1], der zweite [2].
    assert_eq!(
        d.html.matches("<sup class=\"smc-ref\">[1]</sup>").count(),
        2
    );
    assert_eq!(
        d.html.matches("<sup class=\"smc-ref\">[2]</sup>").count(),
        1
    );
    // Nicht anklickbar: keine Anker, keine Adresse als Ziel.
    assert!(!d.html.contains("<a "));
    assert!(!d.html.contains("href="));
    // Zeilenumbrüche bleiben; nie waagrecht scrollen.
    assert!(d.html.contains("white-space:pre-wrap"));
    assert!(d.html.contains("overflow-x:hidden"));
    // Gleiche Liste wie die Textauswertung (Bug 30).
    assert_eq!(
        d.links,
        dav::text_links(&ical::event(&raw).unwrap().description)
    );
}

#[test]
fn ohne_notiz_kein_dokument() {
    assert!(dav::event_description(&termin("")).unwrap().is_none());
    assert!(
        dav::event_description(&termin("DESCRIPTION: \\n \r\n"))
            .unwrap()
            .is_none()
    );
}

#[test]
fn steuer_und_richtungszeichen_entfallen() {
    let raw = termin("DESCRIPTION:Hallo\u{202e}Welt\u{7}!\r\n");
    let d = dav::event_description(&raw).unwrap().unwrap();
    assert!(d.html.contains("HalloWelt!"));
    assert!(!d.html.contains('\u{202e}') && !d.html.contains('\u{7}'));
}

#[test]
fn html_fassung_wird_wie_eine_mail_bereinigt() {
    let html = "<html><body><p onclick=\"x()\">Agenda</p><script>alert(1)</script>\
                <a href=\"https://meet.example.org/r/1\">Teilnehmen</a> \
                <a href=\"mailto:orga@example.org\">Orga</a> \
                <a href=\"javascript:alert(2)\">Böse</a> \
                <a href=\"https://www.example.com/doku\">Doku</a>\
                <img src=\"https://tracker.example.com/p.gif\"></body></html>";
    let value = html
        .replace('\\', "\\\\")
        .replace(';', "\\;")
        .replace(',', "\\,");
    let raw = termin(&format!(
        "DESCRIPTION:Agenda (Text)\r\nX-ALT-DESC;FMTTYPE=text/html:{value}\r\n"
    ));
    assert!(ical::html_description(&raw).is_some());
    let d = dav::event_description(&raw).unwrap().unwrap();
    assert!(!d.html.contains("<script"));
    assert!(!d.html.contains("onclick"));
    assert!(!d.html.contains("javascript:"));
    // Fremdes Bild wird nie geladen, die Adresse steht nicht im Dokument.
    assert!(!d.html.contains("tracker.example.com"));
    // Links nicht anklickbar, nummeriert; nur Web-Adressen in der Liste,
    // andere Nummern bleiben leer (Reihenfolge entspricht den Markierungen).
    assert!(!d.html.contains("href="));
    assert!(
        d.html
            .contains("Teilnehmen<sup class=\"smc-ref\">[1]</sup>")
    );
    let doku = d
        .links
        .iter()
        .position(|l| l == "https://www.example.com/doku")
        .expect("Doku-Link");
    assert!(
        d.html
            .contains(&format!("Doku<sup class=\"smc-ref\">[{}]</sup>", doku + 1))
    );
    assert_eq!(d.links[0], "https://meet.example.org/r/1");
    assert!(
        d.links
            .iter()
            .all(|l| l.is_empty() || l.starts_with("https://") || l.starts_with("http://"))
    );
    assert!(d.links.iter().any(String::is_empty), "mailto ohne Eintrag");
    assert!(d.html.contains("overflow-x:hidden"));
}

#[test]
fn html_fassung_nur_mit_passendem_typ() {
    let raw = termin("DESCRIPTION:Text\r\nX-ALT-DESC;FMTTYPE=text/plain:<b>nein</b>\r\n");
    assert!(ical::html_description(&raw).is_none());
    let d = dav::event_description(&raw).unwrap().unwrap();
    assert!(d.html.contains(">Text</div>"));
    assert!(!d.html.contains("<b>"));
}

#[test]
fn neue_notiz_entfernt_die_alte_html_fassung() {
    let raw = termin("DESCRIPTION:Alt\r\nX-ALT-DESC;FMTTYPE=text/html:<p>Alt</p>\r\n");
    let input = |description: &str| EventInput {
        summary: "Abstimmung".into(),
        location: String::new(),
        description: description.into(),
        timing: Timing::Timed {
            start: 1_797_930_000,
            end: 1_797_933_600,
        },
    };
    // Unveränderte Notiz: HTML-Fassung bleibt.
    let same = ical::update_event(&raw, &input("Alt"), 1_797_000_000).unwrap();
    assert!(ical::html_description(&same).is_some());
    // Geänderte Notiz: HTML-Fassung entfällt, Ansicht zeigt den neuen Text.
    let new = ical::update_event(&raw, &input("Neu https://example.net/n"), 1_797_000_000).unwrap();
    assert!(ical::html_description(&new).is_none());
    let d = dav::event_description(&new).unwrap().unwrap();
    assert!(d.html.contains("Neu "));
    assert_eq!(d.links, ["https://example.net/n"]);
}

#[test]
fn ansicht_liefert_dieselben_nummern() {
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
    db.run(|c| store::set_local(c, true)).unwrap();
    let cal = db
        .run(|c| store::list_collections(c))
        .unwrap()
        .into_iter()
        .find(|c| c.local && c.kind == "calendar")
        .unwrap();
    let coll = db.run(|c| store::collection(c, cal.id)).unwrap();
    let raw = termin(
        "DESCRIPTION:Text https://text.example.org/t\r\n\
         X-ALT-DESC;FMTTYPE=text/html:<a href=\"https://html.example.org/h\">H</a>\r\n",
    );
    let id = db
        .run(|c| store::local_store_new(c, &coll, "h", &raw))
        .unwrap();
    let item = db.run(|c| store::item(c, id)).unwrap();
    match dav::view(&item, &jiff::tz::TimeZone::UTC) {
        ItemView::Event {
            server: Some(v), ..
        } => {
            assert!(v.html_description);
            // Die Liste folgt der angezeigten HTML-Fassung, nicht dem Text.
            assert_eq!(v.links, ["https://html.example.org/h"]);
            assert_eq!(
                v.links,
                dav::event_description(&raw).unwrap().unwrap().links
            );
        }
        _ => panic!(),
    }
}
