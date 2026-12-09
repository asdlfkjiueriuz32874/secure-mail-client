//! Anhang im Standardprogramm öffnen (#153): nur erlaubte Dateitypen,
//! Zufallsname, privater Ordner, Löschen. Nur synthetische Daten.

use mailkern::viewer;

#[test]
fn erlaubte_und_gesperrte_typen() {
    for (name, mime, ext) in [
        ("Rechnung.pdf", "application/octet-stream", Some("pdf")),
        ("FOTO.JPG", "image/jpeg", Some("jpg")),
        ("Bericht.docx", "", Some("docx")),
        ("Tabelle.xlsx", "", Some("xlsx")),
        ("termin.ics", "text/calendar", Some("ics")),
        // Ohne Endung: nach Medientyp.
        ("Rechnung", "application/pdf", Some("pdf")),
        ("scan", "image/png; name=scan", Some("png")),
        (".pdf", "application/pdf", Some("pdf")),
        // Gesperrt: ausführbar, Skripte, HTML/SVG, Archive, Makros.
        ("setup.exe", "application/pdf", None),
        ("Rechnung.pdf.exe", "application/pdf", None),
        ("run.sh", "text/plain", None),
        ("start.command", "", None),
        ("x.bat", "", None),
        ("x.ps1", "", None),
        ("x.app", "", None),
        ("x.dmg", "", None),
        ("x.js", "", None),
        ("x.jar", "", None),
        ("seite.html", "text/html", None),
        ("bild.svg", "image/svg+xml", None),
        ("archiv.zip", "application/zip", None),
        ("makro.docm", "", None),
        ("makro.xlsm", "", None),
        ("verknuepfung.lnk", "", None),
        ("Nachricht.html", "text/html", None),
        ("ohne", "application/octet-stream", None),
        ("ohne", "text/html", None),
    ] {
        assert_eq!(viewer::extension(name, mime), ext, "{name} {mime}");
    }
}

#[test]
fn kopie_mit_zufallsnamen_im_privaten_ordner() {
    let t = tempfile::tempdir().unwrap();
    let dir = t.path().join("geoeffnet");
    let data = b"%PDF-1.4 synthetisch";
    // Der Name des Absenders steuert keinen Pfad.
    let a = viewer::write_copy(&dir, "../../../etc/Rechnung.pdf", "application/pdf", data).unwrap();
    let b = viewer::write_copy(&dir, "Rechnung.pdf", "application/pdf", data).unwrap();
    assert_ne!(a, b);
    for p in [&a, &b] {
        assert_eq!(p.parent().unwrap(), dir);
        let n = p.file_name().unwrap().to_str().unwrap();
        assert!(n.starts_with("anhang-") && n.ends_with(".pdf"), "{n}");
        assert_eq!(n.len(), "anhang-".len() + 32 + ".pdf".len());
        assert_eq!(std::fs::read(p).unwrap(), data);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(mode(&a), 0o600);
    }
    // Gesperrter Typ: nichts geschrieben.
    assert!(viewer::write_copy(&dir, "setup.exe", "application/pdf", data).is_err());
    assert_eq!(
        std::fs::read_dir(&dir)
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with("anhang-")
            })
            .count(),
        2
    );
    // Löschen beim Sperren/Beenden; wiederholbar.
    viewer::clear(&dir).unwrap();
    assert!(!dir.exists());
    viewer::clear(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn symbolischer_link_wird_nicht_verfolgt() {
    let t = tempfile::tempdir().unwrap();
    let ziel = t.path().join("fremd");
    std::fs::create_dir(&ziel).unwrap();
    std::fs::write(ziel.join("wichtig.txt"), b"bleibt").unwrap();
    let dir = t.path().join("geoeffnet");
    std::os::unix::fs::symlink(&ziel, &dir).unwrap();
    // Schreiben in einen umgelenkten Ordner wird abgelehnt.
    assert!(viewer::write_copy(&dir, "a.pdf", "application/pdf", b"x").is_err());
    assert_eq!(std::fs::read_dir(&ziel).unwrap().count(), 1);
    // Löschen entfernt nur den Link, nicht das Ziel.
    viewer::clear(&dir).unwrap();
    assert!(!dir.exists());
    assert_eq!(std::fs::read(ziel.join("wichtig.txt")).unwrap(), b"bleibt");
}
