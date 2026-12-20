//! #179: Export ohne Zeitfenster zwischen Prüfen und Öffnen, Rechte 0600
//! auch bei vorhandenen Dateien, keine Datei nach einer Sperre. Nur
//! synthetische Daten in temporären Ordnern.

use std::fs;
use std::path::PathBuf;

use mailkern::Error;
use mailkern::export::{write, write_checked};

fn ordner() -> (tempfile::TempDir, PathBuf) {
    let t = tempfile::tempdir().unwrap();
    let p = t.path().canonicalize().unwrap();
    (t, p)
}

#[test]
fn nach_sperre_bleibt_keine_datei() {
    let (_t, d) = ordner();
    let p = d.join("anhang.bin");
    assert!(matches!(
        write_checked(&p, b"klartext", || false),
        Err(Error::Cancelled)
    ));
    assert!(!p.exists());
    write_checked(&p, b"klartext", || true).unwrap();
    assert_eq!(fs::read(&p).unwrap(), b"klartext");
}

#[test]
fn ordner_als_ziel_abgelehnt() {
    let (_t, d) = ordner();
    let sub = d.join("sub");
    fs::create_dir(&sub).unwrap();
    assert!(write(&sub, b"x").is_err());
    assert!(sub.is_dir());
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;

    fn modus(p: &std::path::Path) -> u32 {
        fs::metadata(p).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn vorhandene_datei_erhaelt_0600_vor_dem_schreiben() {
        let (_t, d) = ordner();
        let p = d.join("vorhanden.txt");
        fs::write(&p, b"alter inhalt, laenger als der neue").unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o644)).unwrap();
        write(&p, b"neu").unwrap();
        assert_eq!(modus(&p), 0o600);
        assert_eq!(fs::read(&p).unwrap(), b"neu");
        // Neue Dateien weiterhin 0600.
        let n = d.join("neu.txt");
        write(&n, b"x").unwrap();
        assert_eq!(modus(&n), 0o600);
    }

    #[test]
    fn symlink_als_ziel_wird_nicht_verfolgt() {
        let (_t, d) = ordner();
        let ziel = d.join("fremd.txt");
        fs::write(&ziel, b"fremd").unwrap();
        fs::set_permissions(&ziel, fs::Permissions::from_mode(0o644)).unwrap();
        let link = d.join("link.txt");
        symlink(&ziel, &link).unwrap();
        assert!(write(&link, b"klartext").is_err());
        assert_eq!(fs::read(&ziel).unwrap(), b"fremd");
        assert_eq!(modus(&ziel), 0o644);
        // Auch ein Link auf ein noch nicht vorhandenes Ziel legt nichts an.
        let leer = d.join("leer-link");
        let nirgends = d.join("nirgends.txt");
        symlink(&nirgends, &leer).unwrap();
        assert!(write(&leer, b"klartext").is_err());
        assert!(!nirgends.exists());
    }

    #[test]
    fn harter_link_wird_abgelehnt() {
        let (_t, d) = ordner();
        let a = d.join("a.txt");
        fs::write(&a, b"original").unwrap();
        let b = d.join("b.txt");
        fs::hard_link(&a, &b).unwrap();
        assert!(write(&b, b"klartext").is_err());
        assert_eq!(fs::read(&a).unwrap(), b"original");
    }

    #[test]
    fn fifo_blockiert_nicht_und_wird_abgelehnt() {
        let (_t, d) = ordner();
        let p = d.join("rohr");
        let ok = std::process::Command::new("mkfifo")
            .arg(&p)
            .status()
            .is_ok_and(|s| s.success());
        if !ok {
            return; // ohne mkfifo nicht prüfbar
        }
        assert!(write(&p, b"klartext").is_err());
    }

    /// Ein Angreifer tauscht das Ziel laufend zwischen Datei und Link auf
    /// eine fremde Datei: die fremde Datei wird nie erreicht.
    #[test]
    fn link_wechsel_waehrend_des_oeffnens() {
        let (_t, d) = ordner();
        let fremd = d.join("fremd.txt");
        fs::write(&fremd, b"fremd").unwrap();
        let p = d.join("ziel.txt");
        let stop = Arc::new(AtomicBool::new(false));
        let (p2, f2, s2) = (p.clone(), fremd.clone(), stop.clone());
        let angreifer = thread::spawn(move || {
            while !s2.load(Ordering::SeqCst) {
                let _ = fs::remove_file(&p2);
                let _ = symlink(&f2, &p2);
                let _ = fs::remove_file(&p2);
                let _ = fs::write(&p2, b"");
            }
        });
        for _ in 0..2000 {
            let _ = write(&p, b"klartext");
        }
        stop.store(true, Ordering::SeqCst);
        angreifer.join().unwrap();
        assert_eq!(fs::read(&fremd).unwrap(), b"fremd");
    }
}
