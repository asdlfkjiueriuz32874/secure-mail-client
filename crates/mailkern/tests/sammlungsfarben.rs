//! Feature 29: Farbe je Kalender/Adressbuch, nur auf diesem Gerät.
//! Regression: der Abgleich (Neuschreiben der Sammlungen) überschreibt die
//! gewählte Farbe nicht; mit der Sammlung verschwindet auch ihre Farbe.
//! Negativfälle: Farbe außerhalb der Palette, unbekannte Sammlung.

use std::sync::Arc;

use mailkern::Error;
use mailkern::dav::client::{CollectionKind, Found};
use mailkern::dav::store::{self, COLOR_KEYS, CollectionView};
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
    let db = VaultDb::new(vault).unwrap();
    (tmp, db)
}

fn found(kind: CollectionKind, href: &str, name: &str, color: Option<&str>) -> Found {
    Found {
        kind,
        href: href.into(),
        name: name.into(),
        color: color.map(str::to_owned),
    }
}

fn by_name(list: &[CollectionView], name: &str) -> CollectionView {
    list.iter().find(|c| c.name == name).cloned().unwrap()
}

#[test]
fn farbe_uebersteht_den_abgleich() {
    let (_tmp, db) = db();
    let server = [
        found(
            CollectionKind::Calendar,
            "/cal/arbeit/",
            "Arbeit",
            Some("#ff0000"),
        ),
        found(CollectionKind::Calendar, "/cal/privat/", "Privat", None),
        found(
            CollectionKind::Addressbook,
            "/card/kontakte/",
            "Kontakte",
            None,
        ),
    ];
    let acc = db
        .run(|c| {
            store::create_account(
                c,
                "Beispiel",
                "https://dav.example.org/",
                "alice@example.org",
            )
        })
        .unwrap();
    db.run(|c| store::replace_collections(c, &acc.id, &server))
        .unwrap();
    let list = db.run(|c| store::list_collections(c)).unwrap();
    let arbeit = by_name(&list, "Arbeit");
    let kontakte = by_name(&list, "Kontakte");
    // Ausgangswert: Serverfarbe, keine eigene Wahl.
    assert_eq!(arbeit.color.as_deref(), Some("#ff0000"));
    assert_eq!(arbeit.color_key, None);

    db.run(|c| store::set_color(c, arbeit.id, Some("green")))
        .unwrap();
    db.run(|c| store::set_color(c, kontakte.id, Some("purple")))
        .unwrap();

    // Abgleich mit geänderter Serverfarbe und neuem Namen: Wahl bleibt.
    let server2 = [
        found(
            CollectionKind::Calendar,
            "/cal/arbeit/",
            "Arbeit (neu)",
            Some("#0000ff"),
        ),
        found(CollectionKind::Calendar, "/cal/privat/", "Privat", None),
        found(
            CollectionKind::Addressbook,
            "/card/kontakte/",
            "Kontakte",
            None,
        ),
    ];
    db.run(|c| store::replace_collections(c, &acc.id, &server2))
        .unwrap();
    let list = db.run(|c| store::list_collections(c)).unwrap();
    let arbeit2 = by_name(&list, "Arbeit (neu)");
    assert_eq!(arbeit2.id, arbeit.id);
    assert_eq!(arbeit2.color.as_deref(), Some("#0000ff"));
    assert_eq!(arbeit2.color_key.as_deref(), Some("green"));
    assert_eq!(
        by_name(&list, "Kontakte").color_key.as_deref(),
        Some("purple")
    );
    assert_eq!(by_name(&list, "Privat").color_key, None);

    // Zurück auf den Ausgangswert.
    db.run(|c| store::set_color(c, arbeit.id, None)).unwrap();
    let list = db.run(|c| store::list_collections(c)).unwrap();
    assert_eq!(by_name(&list, "Arbeit (neu)").color_key, None);
}

#[test]
fn verschwundene_sammlung_nimmt_ihre_farbe_mit() {
    let (_tmp, db) = db();
    let acc = db
        .run(|c| {
            store::create_account(
                c,
                "Beispiel",
                "https://dav.example.org/",
                "alice@example.org",
            )
        })
        .unwrap();
    let alt = [found(CollectionKind::Calendar, "/cal/alt/", "Alt", None)];
    db.run(|c| store::replace_collections(c, &acc.id, &alt))
        .unwrap();
    let id = db.run(|c| store::list_collections(c)).unwrap()[0].id;
    db.run(|c| store::set_color(c, id, Some("red"))).unwrap();

    // Sammlung verschwindet; eine neue darf die Farbe nicht erben, auch
    // wenn SQLite dieselbe ID vergibt.
    let neu = [found(CollectionKind::Calendar, "/cal/neu/", "Neu", None)];
    db.run(|c| store::replace_collections(c, &acc.id, &neu))
        .unwrap();
    let list = db.run(|c| store::list_collections(c)).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].color_key, None);
    let left: i64 = db
        .run(|c| {
            Ok(
                c.query_row("SELECT count(*) FROM dav_collection_colors", [], |r| {
                    r.get(0)
                })?,
            )
        })
        .unwrap();
    assert_eq!(left, 0);

    // Konto gelöscht: ebenso.
    let id = list[0].id;
    db.run(|c| store::set_color(c, id, Some("blue"))).unwrap();
    db.run(|c| store::delete_account(c, &acc.id)).unwrap();
    let left: i64 = db
        .run(|c| {
            Ok(
                c.query_row("SELECT count(*) FROM dav_collection_colors", [], |r| {
                    r.get(0)
                })?,
            )
        })
        .unwrap();
    assert_eq!(left, 0);
}

#[test]
fn nur_palette_und_vorhandene_sammlungen() {
    let (_tmp, db) = db();
    let acc = db
        .run(|c| {
            store::create_account(
                c,
                "Beispiel",
                "https://dav.example.org/",
                "alice@example.org",
            )
        })
        .unwrap();
    let f = [found(CollectionKind::Calendar, "/cal/a/", "A", None)];
    db.run(|c| store::replace_collections(c, &acc.id, &f))
        .unwrap();
    let id = db.run(|c| store::list_collections(c)).unwrap()[0].id;

    for bad in [
        "#ff0000",
        "var(--accent)",
        "Red",
        "",
        "red;background:url(x)",
        "pink",
    ] {
        assert!(
            matches!(
                db.run(|c| store::set_color(c, id, Some(bad))),
                Err(Error::InvalidInput(_))
            ),
            "{bad}"
        );
    }
    for k in COLOR_KEYS {
        db.run(|c| store::set_color(c, id, Some(k))).unwrap();
    }
    assert!(matches!(
        db.run(|c| store::set_color(c, id + 1000, Some("red"))),
        Err(Error::NotFound)
    ));
    // Auch die Datenbank selbst nimmt nur Palettenwerte an.
    let direct = db.run(|c| {
        Ok(c.execute(
            "INSERT OR REPLACE INTO dav_collection_colors (collection_id, color) VALUES (?1, '#123456')",
            [id],
        )?)
    });
    assert!(direct.is_err());
}
