//! Dateien und Verzeichnisse nur für den eigenen Benutzer anlegen.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::Path;

pub(crate) fn create_private_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

pub(crate) fn create_private_file(path: &Path) -> io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
}

/// Markierungsdateien, mit denen Suchdienste ein Verzeichnis überspringen:
/// Tracker (GNOME) `.trackerignore`/`.nomedia`, Spotlight
/// `.metadata_never_index`. Leer, ohne Inhalt.
pub(crate) const NO_INDEX_MARKERS: [&str; 3] =
    [".trackerignore", ".nomedia", ".metadata_never_index"];

/// Schließt das Tresorverzeichnis von der Betriebssystemsuche aus
/// (Konzept Abschn. 7 „Klartextspuren“). Bestmöglich: Fehler werden
/// gemeldet, verhindern aber nicht das Öffnen. Die Daten selbst sind
/// ohnehin verschlüsselt; der Ausschluss verhindert zusätzlich Kopien oder
/// Metadaten in fremden Suchindizes.
///
/// - Linux: Markierungsdateien für Tracker; Baloo (KDE) indiziert versteckte
///   Ordner wie `~/.local/share` standardmäßig nicht.
/// - macOS: Markierungsdatei; zusätzlich legt die App den Tresor in einem
///   Ordner mit Endung `.noindex` an, den Spotlight nie indiziert.
/// - Windows: Attribut „Inhalt nicht indizieren“ für Ordner und Dateien;
///   neue Dateien im Ordner erben es.
pub fn exclude_from_search(dir: &Path) -> io::Result<()> {
    for m in NO_INDEX_MARKERS {
        let p = dir.join(m);
        if !p.exists() {
            create_private_file(&p)?;
        }
    }
    #[cfg(windows)]
    {
        // Systemprogramm mit festem Pfad (kein Suchpfad, keine Shell).
        let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
        let attrib = Path::new(&root).join("System32").join("attrib.exe");
        let status = std::process::Command::new(attrib)
            .arg("+I")
            .arg(dir)
            .arg("/S")
            .arg("/D")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()?;
        if !status.success() {
            return Err(io::Error::other("attrib +I fehlgeschlagen"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markierungen_angelegt_und_wiederholbar() {
        let t = tempfile::tempdir().unwrap();
        exclude_from_search(t.path()).unwrap();
        exclude_from_search(t.path()).unwrap();
        for m in NO_INDEX_MARKERS {
            assert_eq!(fs::metadata(t.path().join(m)).unwrap().len(), 0);
        }
    }
}
