//! Oberflächenzustand.
//!
//! UI-PERSISTENZ (minimale Schnittstelle der Etappe Design):
//! - `ui_preferences_get` / `ui_preferences_set`: Erscheinungsbild, Breite der
//!   Nachrichtenliste, eingeklappter Lesebereich. Entscheidung des Inhabers
//!   (AGENTS.md Abschn. 8): Diese drei Werte liegen außerhalb des Tresors in
//!   `ui.json` im Konfigurationsordner der App, damit schon der Sperrbildschirm
//!   im gewählten Erscheinungsbild erscheint. Sie enthalten keine Maildaten.
//!   Geschrieben wird nur vom Rust-Kern, nie über WebView-Speicher.
//! - `ui_selection_get` / `ui_selection_set`: zuletzt gewählte Nachricht. Sie
//!   gehört zu den Maildaten und liegt im Tresor (Tabelle `settings`).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use mailkern::store::{self, Db, VaultDb};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, State};

use crate::{AppState, CmdResult};

pub const LIST_WIDTH_MIN: u32 = 280;
pub const LIST_WIDTH_MAX: u32 = 600;
pub const LIST_WIDTH_DEFAULT: u32 = 340;
const FILE: &str = "ui.json";
const SELECTION_KEY: &str = "ui.selection";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemePref {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UiPrefs {
    pub theme: ThemePref,
    pub list_width: u32,
    pub reader_collapsed: bool,
}

impl Default for UiPrefs {
    fn default() -> Self {
        UiPrefs {
            theme: ThemePref::System,
            list_width: LIST_WIDTH_DEFAULT,
            reader_collapsed: false,
        }
    }
}

impl UiPrefs {
    /// Werte auf zulässige Bereiche begrenzen.
    pub fn sanitized(mut self) -> UiPrefs {
        self.list_width = self.list_width.clamp(LIST_WIDTH_MIN, LIST_WIDTH_MAX);
        self
    }
}

/// Liest `ui.json`; fehlt sie oder ist sie ungültig, gelten die Standardwerte.
pub fn load(dir: &Path) -> UiPrefs {
    std::fs::read(dir.join(FILE))
        .ok()
        .filter(|d| d.len() <= 4096)
        .and_then(|d| serde_json::from_slice::<UiPrefs>(&d).ok())
        .unwrap_or_default()
        .sanitized()
}

/// Schreibt `ui.json` atomar (temporäre Datei, dann Umbenennen).
pub fn store(dir: &Path, prefs: &UiPrefs) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!("{FILE}.tmp"));
    let data = serde_json::to_vec_pretty(prefs).map_err(std::io::Error::other)?;
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, dir.join(FILE))
}

fn config_dir(app: &AppHandle) -> CmdResult<PathBuf> {
    app.path()
        .app_config_dir()
        .map_err(|_| "Konfigurationsordner nicht verfügbar.".to_owned())
}

/// Titelleiste passend zur Wahl einfärben (Windows, macOS; Linux je nach
/// Fenstermanager). `System` überlässt die Wahl dem Betriebssystem.
pub fn apply_window_theme(app: &AppHandle, theme: ThemePref) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.set_theme(match theme {
            ThemePref::System => None,
            ThemePref::Light => Some(tauri::Theme::Light),
            ThemePref::Dark => Some(tauri::Theme::Dark),
        });
    }
}

// UI-PERSISTENZ: neuer Befehl (App-Konfiguration, auch im gesperrten Zustand).
#[tauri::command]
pub fn ui_preferences_get(app: AppHandle) -> CmdResult<UiPrefs> {
    Ok(load(&config_dir(&app)?))
}

// UI-PERSISTENZ: neuer Befehl (App-Konfiguration, auch im gesperrten Zustand).
#[tauri::command]
pub fn ui_preferences_set(app: AppHandle, prefs: UiPrefs) -> CmdResult<UiPrefs> {
    let prefs = prefs.sanitized();
    store(&config_dir(&app)?, &prefs)
        .map_err(|_| "Einstellung kann nicht gespeichert werden.".to_owned())?;
    apply_window_theme(&app, prefs.theme);
    Ok(prefs)
}

/// Zuletzt gewählte Nachricht.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Selection {
    pub account_id: String,
    pub folder_id: i64,
    pub message_id: Option<i64>,
}

fn db(state: &AppState) -> CmdResult<VaultDb> {
    state
        .vault()
        .and_then(VaultDb::new)
        .ok_or_else(|| tresor::Error::Locked.to_string())
}

// UI-PERSISTENZ: neuer Befehl (Tresor, nur entsperrt).
#[tauri::command]
pub fn ui_selection_get(state: State<'_, Arc<AppState>>) -> CmdResult<Option<Selection>> {
    let v = db(&state)?
        .run(|c| store::get_setting(c, SELECTION_KEY))
        .map_err(|e| e.to_string())?;
    Ok(v.and_then(|s| serde_json::from_str(&s).ok()))
}

// UI-PERSISTENZ: neuer Befehl (Tresor, nur entsperrt).
#[tauri::command]
pub fn ui_selection_set(state: State<'_, Arc<AppState>>, selection: Selection) -> CmdResult<()> {
    if selection.account_id.len() > 64
        || !selection.account_id.chars().all(|c| c.is_ascii_hexdigit())
    {
        return Err("Ungültige Auswahl.".into());
    }
    let v = serde_json::to_string(&selection).map_err(|_| "Interner Fehler.".to_owned())?;
    db(&state)?
        .run(|c| store::set_setting(c, SELECTION_KEY, &v))
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_ohne_datei_und_bei_ungueltigem_inhalt() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(load(d.path()), UiPrefs::default());
        std::fs::write(d.path().join(FILE), b"{kein json").unwrap();
        assert_eq!(load(d.path()), UiPrefs::default());
        std::fs::write(d.path().join(FILE), br#"{"theme":"lila"}"#).unwrap();
        assert_eq!(load(d.path()), UiPrefs::default());
    }

    #[test]
    fn speichern_und_laden() {
        let d = tempfile::tempdir().unwrap();
        let p = UiPrefs {
            theme: ThemePref::Dark,
            list_width: 420,
            reader_collapsed: true,
        };
        store(d.path(), &p).unwrap();
        assert_eq!(load(d.path()), p);
        assert!(!d.path().join("ui.json.tmp").exists());
    }

    #[test]
    fn breite_wird_begrenzt() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join(FILE), br#"{"listWidth":5000}"#).unwrap();
        assert_eq!(load(d.path()).list_width, LIST_WIDTH_MAX);
        let p = UiPrefs {
            list_width: 10,
            ..Default::default()
        }
        .sanitized();
        assert_eq!(p.list_width, LIST_WIDTH_MIN);
    }

    #[test]
    fn fehlende_felder_bekommen_standard() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join(FILE), br#"{"theme":"light"}"#).unwrap();
        let p = load(d.path());
        assert_eq!(p.theme, ThemePref::Light);
        assert_eq!(p.list_width, LIST_WIDTH_DEFAULT);
        assert!(!p.reader_collapsed);
    }
}
