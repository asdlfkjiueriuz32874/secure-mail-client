//! Labels mit Farbe (nur auf diesem Gerät): setzen, zurücksetzen,
//! Umbenennen behält die Farbe; Negativfälle: Farbe außerhalb der Palette,
//! unbekanntes Label, manipulierter gespeicherter Wert.

use std::sync::Arc;

use mailkern::Error;
use mailkern::labels;
use mailkern::store::{self, Db, VaultDb};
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

#[test]
fn farbe_setzen_umbenennen_zuruecksetzen() {
    let (_t, db) = db();
    let l = db.run(|c| labels::create(c, "Projekt Alpha")).unwrap();
    assert_eq!(l.color, None);
    // Ohne Farbe bleibt das gespeicherte Format wie bisher.
    let raw = db
        .run(|c| store::get_setting(c, "labels"))
        .unwrap()
        .unwrap();
    assert!(!raw.contains("color"), "{raw}");

    let l2 = db
        .run(|c| labels::set_color(c, &l.keyword, Some("orange")))
        .unwrap();
    assert_eq!(l2.color.as_deref(), Some("orange"));
    let r = db
        .run(|c| labels::rename(c, &l.keyword, "Projekt Beta"))
        .unwrap();
    assert_eq!(r.color.as_deref(), Some("orange"));
    assert_eq!(r.keyword, l.keyword);
    let list = db.run(|c| labels::list(c)).unwrap();
    assert_eq!(list[0].color.as_deref(), Some("orange"));

    db.run(|c| labels::set_color(c, &l.keyword, None)).unwrap();
    assert_eq!(db.run(|c| labels::list(c)).unwrap()[0].color, None);
}

#[test]
fn nur_palette_und_bekannte_labels() {
    let (_t, db) = db();
    let l = db.run(|c| labels::create(c, "Rechnung")).unwrap();
    for bad in ["#ff0000", "Red", "", "var(--accent)", "red;x", "pink"] {
        assert!(
            matches!(
                db.run(|c| labels::set_color(c, &l.keyword, Some(bad))),
                Err(Error::InvalidInput(_))
            ),
            "{bad}"
        );
    }
    assert!(matches!(
        db.run(|c| labels::set_color(c, "Unbekannt", Some("red"))),
        Err(Error::NotFound)
    ));
    // Manipulierter Wert im Tresor gelangt nicht in die Oberfläche.
    let json = format!(
        r#"[{{"name":"Rechnung","keyword":"{}","color":"url(x)"}}]"#,
        l.keyword
    );
    db.run(|c| store::set_setting(c, "labels", &json)).unwrap();
    assert_eq!(db.run(|c| labels::list(c)).unwrap()[0].color, None);
}
