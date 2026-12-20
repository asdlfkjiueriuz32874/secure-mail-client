//! Anhänge als Klartextkopie speichern, nur auf ausdrückliche Anweisung.
//!
//! - Den Zielpfad wählt der Nutzer im Systemdialog, den der Kern öffnet.
//!   Vom Absender gelieferte Dateinamen dienen nur als Vorschlag und sind
//!   bereinigt; sie bestimmen nie einen Pfad.
//! - Es gibt keine temporären Dateien: Die Daten werden direkt in die
//!   gewählte Datei geschrieben. Bei einem Fehler wird die Teildatei entfernt.
//! - #179: Die Datei wird in einem Schritt geöffnet, ohne einem
//!   symbolischen Link als letzter Pfadkomponente zu folgen (Unix
//!   `O_NOFOLLOW`, Windows `FILE_FLAG_OPEN_REPARSE_POINT`). Art, Verknüpfungen
//!   und Rechte werden am geöffneten Deskriptor geprüft bzw. gesetzt, nicht
//!   erneut über den Pfad: kein Zeitfenster zwischen Prüfen und Öffnen.
//!   Nur reguläre Dateien mit genau einem Namen (keine harten Links). Unter
//!   Unix werden die Rechte vor dem Schreiben auf 0600 gesetzt, auch bei einer
//!   vorhandenen Datei; erst danach wird gekürzt und geschrieben.
//! - Grenze: Symbolische Links in übergeordneten Ordnern werden gefolgt; den
//!   Ordner wählt der Nutzer selbst im Systemdialog.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::Path;

use crate::error::{Error, Result};

const WRITE_FAILED: Error = Error::InvalidInput("Datei konnte nicht geschrieben werden");
const NOT_REGULAR: Error = Error::InvalidInput("Ziel ist ein Ordner oder eine Verknüpfung");

/// Schreibt `data` nach `path`. Der Pfad muss absolut sein, das
/// Elternverzeichnis existieren und das Ziel darf kein Verzeichnis und kein
/// symbolischer Link sein.
pub fn write(path: &Path, data: &[u8]) -> Result<()> {
    write_checked(path, data, || true)
}

/// Wie [`write`]; danach muss `still_valid` (z. B. die Tresor-Sitzung)
/// noch gelten, sonst wird die Datei wieder entfernt und
/// [`Error::Cancelled`] gemeldet (#179): nach einer Sperre entsteht keine
/// neue Exportdatei.
pub fn write_checked(path: &Path, data: &[u8], still_valid: impl Fn() -> bool) -> Result<()> {
    if !path.is_absolute() {
        return Err(Error::InvalidInput("Zielpfad muss absolut sein"));
    }
    let parent = path
        .parent()
        .ok_or(Error::InvalidInput("Zielpfad ist ungültig"))?;
    if !parent.is_dir() {
        return Err(Error::InvalidInput("Zielordner existiert nicht"));
    }
    let mut f = open_target(path)?;
    let r = prepare(&f).and_then(|()| {
        f.set_len(0)?;
        f.write_all(data)?;
        f.sync_all()
    });
    drop(f);
    if r.is_err() {
        let _ = fs::remove_file(path);
        return Err(WRITE_FAILED);
    }
    if !still_valid() {
        let _ = fs::remove_file(path);
        return Err(Error::Cancelled);
    }
    Ok(())
}

/// Öffnet bzw. legt an, ohne einem Link als letzter Komponente zu folgen und
/// ohne zu kürzen; prüft danach am Deskriptor.
fn open_target(path: &Path) -> Result<File> {
    let mut opts = OpenOptions::new();
    opts.write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT: Verknüpfung selbst öffnen, nicht ihr Ziel.
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let f = match opts.open(path) {
        Ok(f) => f,
        // Unix: ELOOP bei einem Link als letzter Komponente; Ordner.
        Err(_) if is_link_or_dir(path) => return Err(NOT_REGULAR),
        Err(_) => return Err(WRITE_FAILED),
    };
    let meta = f.metadata().map_err(|_| WRITE_FAILED)?;
    if !meta.file_type().is_file() {
        return Err(NOT_REGULAR);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() > 1 {
            return Err(Error::InvalidInput(
                "Ziel hat weitere Verknüpfungen (harter Link)",
            ));
        }
    }
    Ok(f)
}

/// Rechte vor dem Schreiben setzen (Unix 0600, am Deskriptor).
fn prepare(f: &File) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        f.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    let _ = f;
    Ok(())
}

fn is_link_or_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink() || m.is_dir())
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
