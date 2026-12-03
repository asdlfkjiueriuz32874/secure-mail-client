//! Anhänge als Klartextkopie speichern, nur auf ausdrückliche Anweisung.
//!
//! - Den Zielpfad wählt der Nutzer im Systemdialog, den der Kern öffnet.
//!   Vom Absender gelieferte Dateinamen dienen nur als Vorschlag und sind
//!   bereinigt; sie bestimmen nie einen Pfad.
//! - Es gibt keine temporären Dateien: Die Daten werden direkt in die
//!   gewählte Datei geschrieben. Bei einem Fehler wird die Teildatei entfernt.
//! - Unter Unix erhält die Datei die Rechte 0600.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

use crate::error::{Error, Result};

/// Schreibt `data` nach `path`. Der Pfad muss absolut sein, das
/// Elternverzeichnis existieren und das Ziel darf kein Verzeichnis und kein
/// symbolischer Link sein.
pub fn write(path: &Path, data: &[u8]) -> Result<()> {
    if !path.is_absolute() {
        return Err(Error::InvalidInput("Zielpfad muss absolut sein"));
    }
    let parent = path
        .parent()
        .ok_or(Error::InvalidInput("Zielpfad ist ungültig"))?;
    if !parent.is_dir() {
        return Err(Error::InvalidInput("Zielordner existiert nicht"));
    }
    if let Ok(meta) = fs::symlink_metadata(path)
        && (meta.file_type().is_symlink() || meta.is_dir())
    {
        return Err(Error::InvalidInput(
            "Ziel ist ein Ordner oder eine Verknüpfung",
        ));
    }
    let mut opts = OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let io = |_| Error::InvalidInput("Datei konnte nicht geschrieben werden");
    let mut f = opts.open(path).map_err(io)?;
    let r = f.write_all(data).and_then(|_| f.sync_all());
    drop(f);
    if r.is_err() {
        let _ = fs::remove_file(path);
        return Err(Error::InvalidInput("Datei konnte nicht geschrieben werden"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schreibt_genau_die_daten() {
        let d = tempfile_dir();
        let p = d.join("a.bin");
        write(&p, b"\x00\x01abc").unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"\x00\x01abc");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&p).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn ungueltige_ziele() {
        let d = tempfile_dir();
        assert!(write(Path::new("relativ.bin"), b"x").is_err());
        assert!(write(&d.join("fehlt").join("a.bin"), b"x").is_err());
        assert!(write(&d, b"x").is_err(), "Verzeichnis als Ziel");
        #[cfg(unix)]
        {
            let ziel = d.join("echt");
            fs::write(&ziel, b"alt").unwrap();
            let link = d.join("link");
            std::os::unix::fs::symlink(&ziel, &link).unwrap();
            assert!(write(&link, b"neu").is_err(), "symbolischer Link");
            assert_eq!(fs::read(&ziel).unwrap(), b"alt");
        }
        fs::remove_dir_all(d).unwrap();
    }

    fn tempfile_dir() -> std::path::PathBuf {
        let mut b = [0u8; 8];
        getrandom::fill(&mut b).unwrap();
        let d = std::env::temp_dir().join(format!(
            "smc-export-{}",
            b.iter().map(|x| format!("{x:02x}")).collect::<String>()
        ));
        fs::create_dir(&d).unwrap();
        d
    }
}
