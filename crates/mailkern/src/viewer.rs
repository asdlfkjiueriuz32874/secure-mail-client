//! Anhänge im Standardprogramm des Systems öffnen (#153, Feature 44).
//!
//! Entscheidung des Inhabers (2026-12-09): Anhänge lassen sich nach
//! ausdrücklicher Bestätigung ohne „Speichern unter“ im Standardprogramm
//! öffnen. Dafür braucht das fremde Programm eine Datei; sie ist eine
//! Klartextkopie außerhalb des Tresors. Schutzmaßnahmen:
//!
//! - Nur Dateitypen aus einer festen Liste (Dokumente, Bilder, Audio,
//!   Video). Keine ausführbaren Dateien, Skripte, HTML/SVG (liefen im
//!   Browser), Archive oder Office-Dateien mit Makros (`docm` usw.).
//! - Den Dateinamen bestimmt der Kern: Zufallsname plus Endung aus der
//!   Liste. Der Name des Absenders steuert nie einen Pfad.
//! - Eigener App-Ordner (Unix 0700), Datei 0600, von der Systemsuche
//!   ausgeschlossen; unter Windows mit „Mark of the Web“ (Office öffnet in
//!   der geschützten Ansicht).
//! - Der Ordner wird beim Sperren, beim Beenden und beim nächsten Start
//!   gelöscht.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::error::{Error, Result};

/// Erlaubte Endungen. Alles andere nur über „Speichern unter“.
const ALLOWED: &[&str] = &[
    "pdf", "txt", "csv", "rtf", "png", "jpg", "jpeg", "gif", "webp", "heic", "bmp", "tif", "tiff",
    "doc", "docx", "xls", "xlsx", "ppt", "pptx", "odt", "ods", "odp", "pages", "numbers", "key",
    "mp3", "m4a", "wav", "mp4", "mov", "ics", "vcf",
];

/// Endung nach Medientyp, wenn der Name keine Endung trägt.
const BY_MIME: &[(&str, &str)] = &[
    ("application/pdf", "pdf"),
    ("text/plain", "txt"),
    ("text/csv", "csv"),
    ("application/rtf", "rtf"),
    ("image/png", "png"),
    ("image/jpeg", "jpg"),
    ("image/gif", "gif"),
    ("image/webp", "webp"),
    ("image/heic", "heic"),
    ("image/bmp", "bmp"),
    ("image/tiff", "tiff"),
    ("application/msword", "doc"),
    (
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "docx",
    ),
    ("application/vnd.ms-excel", "xls"),
    (
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "xlsx",
    ),
    ("application/vnd.ms-powerpoint", "ppt"),
    (
        "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "pptx",
    ),
    ("application/vnd.oasis.opendocument.text", "odt"),
    ("application/vnd.oasis.opendocument.spreadsheet", "ods"),
    ("application/vnd.oasis.opendocument.presentation", "odp"),
    ("audio/mpeg", "mp3"),
    ("audio/mp4", "m4a"),
    ("audio/wav", "wav"),
    ("video/mp4", "mp4"),
    ("video/quicktime", "mov"),
    ("text/calendar", "ics"),
    ("text/vcard", "vcf"),
];

/// Endung, unter der ein Anhang geöffnet werden darf, oder `None`.
/// Trägt der Name eine Endung, entscheidet sie allein (eine unbekannte
/// Endung wird nicht über den Medientyp „umgedeutet“).
pub fn extension(name: &str, mime: &str) -> Option<&'static str> {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    match base.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => {
            let ext = ext.to_ascii_lowercase();
            ALLOWED.iter().copied().find(|a| *a == ext)
        }
        _ => {
            let mime = mime
                .split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            BY_MIME.iter().find(|(m, _)| *m == mime).map(|(_, e)| *e)
        }
    }
}

pub fn openable(name: &str, mime: &str) -> bool {
    extension(name, mime).is_some()
}

/// Legt den Ordner für geöffnete Anhänge an (Unix 0700). Ein vorhandener
/// symbolischer Link oder eine Datei an dieser Stelle ist ein Fehler.
fn ensure_dir(dir: &Path) -> Result<()> {
    let io = |_| Error::InvalidInput("Ordner für geöffnete Anhänge nicht verfügbar");
    match fs::symlink_metadata(dir) {
        Ok(m) if m.is_dir() && !m.file_type().is_symlink() => {}
        Ok(_) => {
            return Err(Error::InvalidInput(
                "Ordner für geöffnete Anhänge nicht verfügbar",
            ));
        }
        Err(_) => {
            let mut b = fs::DirBuilder::new();
            b.recursive(false);
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                b.mode(0o700);
            }
            b.create(dir).map_err(io)?;
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).map_err(io)?;
    }
    // Bestmöglich: Ausschluss aus der Systemsuche.
    let _ = tresor::exclude_from_search(dir);
    Ok(())
}

/// Schreibt die Kopie zum Öffnen und gibt ihren Pfad zurück. Der Name ist
/// zufällig, die Endung stammt aus der festen Liste.
pub fn write_copy(dir: &Path, name: &str, mime: &str, data: &[u8]) -> Result<PathBuf> {
    let ext = extension(name, mime).ok_or(Error::InvalidInput(
        "Dieser Dateityp kann nicht direkt geöffnet werden. Bitte „Speichern …“ verwenden.",
    ))?;
    ensure_dir(dir)?;
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|_| Error::Encryption)?;
    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
    let path = dir.join(format!("anhang-{hex}.{ext}"));
    crate::export::write(&path, data)?;
    mark_downloaded(&path);
    Ok(path)
}

/// Windows: „Mark of the Web“ (Zone Internet), damit z. B. Office die Datei
/// in der geschützten Ansicht öffnet. Bestmöglich.
#[cfg(windows)]
fn mark_downloaded(path: &Path) {
    let mut ads = path.as_os_str().to_owned();
    ads.push(":Zone.Identifier");
    let _ = fs::write(PathBuf::from(ads), b"[ZoneTransfer]\r\nZoneId=3\r\n");
}

#[cfg(not(windows))]
fn mark_downloaded(_path: &Path) {}

/// Löscht alle geöffneten Kopien (beim Sperren, Beenden und Start).
/// Fehlt der Ordner, ist nichts zu tun. Ein symbolischer Link wird nur
/// entfernt, nie verfolgt.
pub fn clear(dir: &Path) -> io::Result<()> {
    match fs::symlink_metadata(dir) {
        Ok(m) if m.file_type().is_symlink() || !m.is_dir() => fs::remove_file(dir),
        Ok(_) => fs::remove_dir_all(dir),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}
