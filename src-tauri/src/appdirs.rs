//! App-Ordner und Umzug des Bezeichners (#188).
//!
//! Tauri legt Konfiguration, Daten (mit Tresor), lokale Daten und Cache
//! unter `<Basisordner>/<identifier>` ab. Mit dem Umzug der Repos nach
//! `h2-invent-smc` heißt der Bezeichner jetzt
//! `io.github.h2-invent-smc.securemailclient`. Damit die Daten auf dem
//! Gerät erhalten bleiben, zieht [`migrate`] die alten Ordner um, und zwar
//! **vor** dem Start von Tauri, bevor Tauri oder ein Plugin einen neuen Ordner
//! anlegt:
//!
//! - Gibt es nur den alten Ordner: als Ganzes umbenennen (atomar).
//! - Gibt es beide (z. B. nach einem unterbrochenen Lauf): Einträge, die im
//!   neuen Ordner fehlen, werden verschoben. Nichts wird überschrieben oder
//!   gelöscht; ein leerer alter Ordner wird entfernt.
//! - Scheitert das Umbenennen (z. B. weil die alte Version noch läuft und
//!   unter Windows Dateien offen hält), nutzt die App für diesen Start den
//!   alten Ordner ([`config`], [`data`], [`local_data`]) und versucht es beim
//!   nächsten Start erneut. Die Daten werden nie auf zwei Ordner verteilt
//!   benutzt.
//!
//! Den Pfad bestimmt allein der Kern (Basisordner des Systems und feste
//! Bezeichner), nie eine Eingabe von außen.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use tauri::{AppHandle, Manager, Runtime};

/// Bezeichner bis #188 (alter GitHub-Name).
pub const OLD_IDENTIFIER: &str = "io.github.asdlfkjiueriuz32874.securemailclient";

/// Ergebnis für einen Basisordner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Moved {
    /// Kein alter Ordner: nichts zu tun.
    Nothing,
    /// Alter Ordner als Ganzes umbenannt.
    Renamed,
    /// Beide vorhanden: fehlende Einträge verschoben. `left`: Einträge, die
    /// im alten Ordner bleiben (gleicher Name existiert schon im neuen).
    Merged { moved: usize, left: usize },
    /// Umbenennen gescheitert: dieser Start nutzt den alten Ordner.
    UseOld,
}

/// Zieht `<base>/<old>` nach `<base>/<new>` um (siehe Modul).
pub fn migrate_base(base: &Path, old: &str, new: &str) -> Moved {
    let from = base.join(old);
    let to = base.join(new);
    // Auch ein symbolischer Link als alter Ordner wird als Ganzes umbenannt.
    if std::fs::symlink_metadata(&from).is_err() {
        return Moved::Nothing;
    }
    if std::fs::symlink_metadata(&to).is_err() {
        return match std::fs::rename(&from, &to) {
            Ok(()) => Moved::Renamed,
            Err(_) => Moved::UseOld,
        };
    }
    // Beide vorhanden: nur zusammenführen, wenn beides echte Ordner sind.
    let both_dirs = std::fs::symlink_metadata(&from).is_ok_and(|m| m.is_dir())
        && std::fs::symlink_metadata(&to).is_ok_and(|m| m.is_dir());
    if !both_dirs {
        return Moved::UseOld;
    }
    let Ok(entries) = std::fs::read_dir(&from) else {
        return Moved::UseOld;
    };
    let (mut moved, mut left) = (0, 0);
    for entry in entries.flatten() {
        let target = to.join(entry.file_name());
        if std::fs::symlink_metadata(&target).is_ok() {
            left += 1; // nie überschreiben
            continue;
        }
        match std::fs::rename(entry.path(), &target) {
            Ok(()) => moved += 1,
            Err(_) => left += 1,
        }
    }
    if left == 0 {
        // Nur entfernen, wenn wirklich leer (remove_dir löscht nichts anderes).
        let _ = std::fs::remove_dir(&from);
    }
    Moved::Merged { moved, left }
}

/// Basisordner, aus denen Tauri die App-Ordner bildet (wie `tauri::path`
/// unter Windows, macOS und Linux). Doppelte (macOS: Konfiguration = Daten)
/// erscheinen einmal.
fn bases() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = [
        dirs::config_dir(),
        dirs::data_dir(),
        dirs::data_local_dir(),
        dirs::cache_dir(),
    ]
    .into_iter()
    .flatten()
    .collect();
    v.dedup();
    let mut out: Vec<PathBuf> = Vec::new();
    for b in v {
        if !out.contains(&b) {
            out.push(b);
        }
    }
    out
}

/// Basisordner, für die dieser Start den alten Ordner nutzt.
static USE_OLD: OnceLock<Vec<PathBuf>> = OnceLock::new();

/// Vor `tauri::Builder` aufrufen. `new` ist der Bezeichner aus
/// `tauri.conf.json`.
pub fn migrate(new: &str) {
    let mut use_old = Vec::new();
    for base in bases() {
        if migrate_base(&base, OLD_IDENTIFIER, new) == Moved::UseOld {
            use_old.push(base);
        }
    }
    let _ = USE_OLD.set(use_old);
}

/// Wählt den alten Ordner, wenn für diesen Basisordner die Migration
/// gescheitert ist; sonst den von Tauri.
fn pick(tauri_dir: tauri::Result<PathBuf>) -> tauri::Result<PathBuf> {
    let dir = tauri_dir?;
    let Some(base) = dir.parent() else {
        return Ok(dir);
    };
    let use_old = USE_OLD.get().is_some_and(|v| v.iter().any(|b| b == base));
    Ok(if use_old {
        base.join(OLD_IDENTIFIER)
    } else {
        dir
    })
}

/// App-Konfigurationsordner (`ui.json`, `sperr-hinweise.json`, Relay …).
pub fn config<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<PathBuf> {
    pick(app.path().app_config_dir())
}

/// App-Datenordner (Tresor, geöffnete Anhänge).
pub fn data<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<PathBuf> {
    pick(app.path().app_data_dir())
}

/// Lokaler App-Datenordner (geladene Updates).
pub fn local_data<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<PathBuf> {
    pick(app.path().app_local_data_dir())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const NEW: &str = "io.github.h2-invent-smc.securemailclient";

    #[test]
    fn bezeichner_passt_zur_konfiguration() {
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        assert_eq!(conf["identifier"], NEW);
        assert_eq!(crate::APP_IDENTIFIER, NEW);
        assert_ne!(OLD_IDENTIFIER, NEW);
    }

    #[test]
    fn alter_ordner_wird_umbenannt() {
        let t = tempfile::tempdir().unwrap();
        let old = t.path().join(OLD_IDENTIFIER);
        fs::create_dir_all(old.join("tresor")).unwrap();
        fs::write(old.join("tresor/tresor.json"), b"synthetisch").unwrap();
        fs::write(old.join("ui.json"), b"{}").unwrap();
        assert_eq!(migrate_base(t.path(), OLD_IDENTIFIER, NEW), Moved::Renamed);
        assert!(!old.exists());
        let new = t.path().join(NEW);
        assert_eq!(
            fs::read(new.join("tresor/tresor.json")).unwrap(),
            b"synthetisch"
        );
        assert!(new.join("ui.json").exists());
        // Zweiter Start: nichts mehr zu tun.
        assert_eq!(migrate_base(t.path(), OLD_IDENTIFIER, NEW), Moved::Nothing);
    }

    #[test]
    fn ohne_alten_ordner_nichts() {
        let t = tempfile::tempdir().unwrap();
        assert_eq!(migrate_base(t.path(), OLD_IDENTIFIER, NEW), Moved::Nothing);
        assert!(!t.path().join(NEW).exists());
    }

    #[test]
    fn beide_vorhanden_ohne_ueberschreiben() {
        let t = tempfile::tempdir().unwrap();
        let (old, new) = (t.path().join(OLD_IDENTIFIER), t.path().join(NEW));
        fs::create_dir_all(old.join("tresor")).unwrap();
        fs::write(old.join("tresor/daten.db"), b"alt").unwrap();
        fs::write(old.join("ui.json"), b"alt").unwrap();
        fs::create_dir_all(&new).unwrap();
        fs::write(new.join("ui.json"), b"neu").unwrap();
        assert_eq!(
            migrate_base(t.path(), OLD_IDENTIFIER, NEW),
            Moved::Merged { moved: 1, left: 1 }
        );
        // Fehlendes verschoben, Vorhandenes nicht überschrieben, Rest bleibt.
        assert_eq!(fs::read(new.join("tresor/daten.db")).unwrap(), b"alt");
        assert_eq!(fs::read(new.join("ui.json")).unwrap(), b"neu");
        assert_eq!(fs::read(old.join("ui.json")).unwrap(), b"alt");
        // Leerer neuer Ordner (z. B. vorher angelegt): alles verschoben,
        // alter Ordner entfernt.
        fs::remove_file(old.join("ui.json")).unwrap();
        assert_eq!(
            migrate_base(t.path(), OLD_IDENTIFIER, NEW),
            Moved::Merged { moved: 0, left: 0 }
        );
        assert!(!old.exists());
    }

    #[test]
    fn gescheitertes_umbenennen_nutzt_den_alten_ordner() {
        let t = tempfile::tempdir().unwrap();
        let old = t.path().join(OLD_IDENTIFIER);
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("ui.json"), b"alt").unwrap();
        // Ziel ist eine Datei: weder umbenennen noch zusammenführen.
        fs::write(t.path().join(NEW), b"keine-ordner").unwrap();
        assert_eq!(migrate_base(t.path(), OLD_IDENTIFIER, NEW), Moved::UseOld);
        assert_eq!(fs::read(old.join("ui.json")).unwrap(), b"alt");
        assert_eq!(fs::read(t.path().join(NEW)).unwrap(), b"keine-ordner");
    }

    #[test]
    fn tresor_nach_dem_umzug_entsperrbar() {
        let t = tempfile::tempdir().unwrap();
        let pw = testserver::random_secret();
        let old = t.path().join(OLD_IDENTIFIER).join("tresor");
        let v = tresor::Vault::create(&old, &pw, tresor::KdfParams::MINIMUM).unwrap();
        v.with_conn(|c, _| {
            Ok(c.execute_batch("CREATE TABLE x (a TEXT); INSERT INTO x VALUES ('synthetisch');")?)
        })
        .unwrap();
        v.lock();
        drop(v);
        assert_eq!(migrate_base(t.path(), OLD_IDENTIFIER, NEW), Moved::Renamed);
        let v = tresor::Vault::open(&t.path().join(NEW).join("tresor")).unwrap();
        v.unlock(&pw).unwrap();
        let a: String = v
            .with_conn(|c, _| Ok(c.query_row("SELECT a FROM x", [], |r| r.get(0))?))
            .unwrap();
        assert_eq!(a, "synthetisch");
    }
}
