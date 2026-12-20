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
const CONVERSATION_EXPANDED_KEY: &str = "ui.conversation_expanded";

/// Konversationen anfangs aufgeklappt (#136); Standard zugeklappt.
/// Nur der gespeicherte Wert `1` klappt auf.
#[tauri::command]
pub fn conversation_expand_get(state: State<'_, Arc<AppState>>) -> CmdResult<bool> {
    let v = db(&state)?
        .run(|c| store::get_setting(c, CONVERSATION_EXPANDED_KEY))
        .map_err(|e| e.to_string())?;
    Ok(v.is_some_and(|v| v.trim() == "1"))
}

#[tauri::command]
pub fn conversation_expand_set(state: State<'_, Arc<AppState>>, on: bool) -> CmdResult<bool> {
    db(&state)?
        .run(|c| store::set_setting(c, CONVERSATION_EXPANDED_KEY, if on { "1" } else { "0" }))
        .map_err(|e| e.to_string())?;
    Ok(on)
}

/// HTML-Fassung standardmäßig anzeigen (Feature 31, Änderungsantrag #123).
const HTML_DEFAULT_KEY: &str = "ui.html_default";
/// Verweildauer bis „gelesen“ in Sekunden (Tresor, gehört zum Mailverhalten).
const READ_AFTER_KEY: &str = "ui.read_after_seconds";
/// Zulässige Verweildauern; Standard 3 s (AGENTS.md Abschn. 8).
pub const READ_AFTER_CHOICES: [u32; 4] = [1, 2, 3, 5];
pub const READ_AFTER_DEFAULT: u32 = 3;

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
    /// Gemeinsamer Posteingang war geöffnet (Feature 39).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unified: bool,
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

/// Gespeicherter Wert, nur wenn zulässig; sonst Standard.
fn read_after_from(v: Option<&str>) -> u32 {
    v.and_then(|s| s.trim().parse::<u32>().ok())
        .filter(|n| READ_AFTER_CHOICES.contains(n))
        .unwrap_or(READ_AFTER_DEFAULT)
}

/// Verweildauer bis „gelesen“ (Sekunden).
#[tauri::command]
pub fn read_after_get(state: State<'_, Arc<AppState>>) -> CmdResult<u32> {
    let v = db(&state)?
        .run(|c| store::get_setting(c, READ_AFTER_KEY))
        .map_err(|e| e.to_string())?;
    Ok(read_after_from(v.as_deref()))
}

/// Setzt die Verweildauer; nur Werte aus [`READ_AFTER_CHOICES`].
#[tauri::command]
pub fn read_after_set(state: State<'_, Arc<AppState>>, seconds: u32) -> CmdResult<u32> {
    if !READ_AFTER_CHOICES.contains(&seconds) {
        return Err("Ungültige Eingabe: erlaubt sind 1, 2, 3 oder 5 Sekunden.".into());
    }
    db(&state)?
        .run(|c| store::set_setting(c, READ_AFTER_KEY, &seconds.to_string()))
        .map_err(|e| e.to_string())?;
    Ok(seconds)
}

const CONVERSATION_KEY: &str = "ui.conversation_view";

/// Konversationsansicht (Feature 33); Standard aus (Einzelnachrichten).
/// Nur der gespeicherte Wert `1` schaltet ein.
#[tauri::command]
pub fn conversation_view_get(state: State<'_, Arc<AppState>>) -> CmdResult<bool> {
    let v = db(&state)?
        .run(|c| store::get_setting(c, CONVERSATION_KEY))
        .map_err(|e| e.to_string())?;
    Ok(v.is_some_and(|v| v.trim() == "1"))
}

#[tauri::command]
pub fn conversation_view_set(state: State<'_, Arc<AppState>>, on: bool) -> CmdResult<bool> {
    db(&state)?
        .run(|c| store::set_setting(c, CONVERSATION_KEY, if on { "1" } else { "0" }))
        .map_err(|e| e.to_string())?;
    Ok(on)
}

/// HTML-Fassung standardmäßig anzeigen (Standard aus; nur „1“ zählt).
#[tauri::command]
pub fn html_default_get(state: State<'_, Arc<AppState>>) -> CmdResult<bool> {
    let v = db(&state)?
        .run(|c| store::get_setting(c, HTML_DEFAULT_KEY))
        .map_err(|e| e.to_string())?;
    Ok(v.as_deref() == Some("1"))
}

#[tauri::command]
pub fn html_default_set(state: State<'_, Arc<AppState>>, on: bool) -> CmdResult<bool> {
    db(&state)?
        .run(|c| store::set_setting(c, HTML_DEFAULT_KEY, if on { "1" } else { "0" }))
        .map_err(|e| e.to_string())?;
    Ok(on)
}

/// Standardansicht des Kalenders (#157): Monat, Woche oder Tag (Tresor).
const CALENDAR_VIEW_KEY: &str = "calendar.default_view";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CalendarView {
    #[default]
    Month,
    Week,
    Day,
}

impl CalendarView {
    fn as_str(self) -> &'static str {
        match self {
            CalendarView::Month => "month",
            CalendarView::Week => "week",
            CalendarView::Day => "day",
        }
    }
}

/// Gespeicherter Wert, nur wenn zulässig; sonst Monat.
fn calendar_view_from(v: Option<&str>) -> CalendarView {
    match v.map(str::trim) {
        Some("week") => CalendarView::Week,
        Some("day") => CalendarView::Day,
        _ => CalendarView::Month,
    }
}

#[tauri::command]
pub fn calendar_view_get(state: State<'_, Arc<AppState>>) -> CmdResult<CalendarView> {
    let v = db(&state)?
        .run(|c| store::get_setting(c, CALENDAR_VIEW_KEY))
        .map_err(|e| e.to_string())?;
    Ok(calendar_view_from(v.as_deref()))
}

/// Unbekannte Werte lehnt schon die Deserialisierung ab.
#[tauri::command]
pub fn calendar_view_set(
    state: State<'_, Arc<AppState>>,
    view: CalendarView,
) -> CmdResult<CalendarView> {
    db(&state)?
        .run(|c| store::set_setting(c, CALENDAR_VIEW_KEY, view.as_str()))
        .map_err(|e| e.to_string())?;
    Ok(view)
}

/// Arbeitszeit im Kalender (#171), Tresor.
const WORK_HOURS_KEY: &str = "calendar.work_hours";

/// Arbeitszeit: Beginn und Ende in Minuten seit Mitternacht, Arbeitstage
/// nach ISO (1 = Montag … 7 = Sonntag). Außerhalb zeigt der Kalender die
/// Zeit dunkler.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkHours {
    pub enabled: bool,
    pub start: u16,
    pub end: u16,
    pub days: Vec<u8>,
}

impl Default for WorkHours {
    fn default() -> Self {
        WorkHours {
            enabled: true,
            start: 8 * 60,
            end: 17 * 60,
            days: vec![1, 2, 3, 4, 5],
        }
    }
}

impl WorkHours {
    /// Beginn vor Ende, beides innerhalb des Tages, Tage 1–7 ohne Doppelte.
    fn valid(&self) -> bool {
        let mut seen = [false; 8];
        self.start < self.end
            && self.end <= 24 * 60
            && self.days.len() <= 7
            && self
                .days
                .iter()
                .all(|&d| (1..=7).contains(&d) && !std::mem::replace(&mut seen[d as usize], true))
    }
}

/// Gespeicherter Wert, nur wenn gültig; sonst der Standard (8–17 Uhr, Mo–Fr).
fn work_hours_from(v: Option<&str>) -> WorkHours {
    v.and_then(|s| serde_json::from_str::<WorkHours>(s).ok())
        .filter(WorkHours::valid)
        .unwrap_or_default()
}

#[tauri::command]
pub fn work_hours_get(state: State<'_, Arc<AppState>>) -> CmdResult<WorkHours> {
    let v = db(&state)?
        .run(|c| store::get_setting(c, WORK_HOURS_KEY))
        .map_err(|e| e.to_string())?;
    Ok(work_hours_from(v.as_deref()))
}

#[tauri::command]
pub fn work_hours_set(state: State<'_, Arc<AppState>>, hours: WorkHours) -> CmdResult<WorkHours> {
    if !hours.valid() {
        return Err("Arbeitszeit ungültig: Der Beginn muss vor dem Ende liegen.".into());
    }
    let mut hours = hours;
    hours.days.sort_unstable();
    let json = serde_json::to_string(&hours).map_err(|e| e.to_string())?;
    db(&state)?
        .run(|c| store::set_setting(c, WORK_HOURS_KEY, &json))
        .map_err(|e| e.to_string())?;
    Ok(hours)
}

/// Schriftfarbe markierter Nachrichten in der Liste (#169), Tresor.
const FLAG_COLOR_KEY: &str = "ui.flag_color";

/// Wählbare Farben; `None` = normale Schriftfarbe. Die Farbwerte (hell und
/// dunkel, je ≥ 4,5:1) stehen als Tokens in `src/app.css`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FlagColor {
    None,
    #[default]
    Red,
    Orange,
    Green,
    Blue,
    Purple,
}

impl FlagColor {
    fn as_str(self) -> &'static str {
        match self {
            FlagColor::None => "none",
            FlagColor::Red => "red",
            FlagColor::Orange => "orange",
            FlagColor::Green => "green",
            FlagColor::Blue => "blue",
            FlagColor::Purple => "purple",
        }
    }
}

/// Gespeicherter Wert, nur wenn zulässig; sonst Rot.
fn flag_color_from(v: Option<&str>) -> FlagColor {
    match v.map(str::trim) {
        Some("none") => FlagColor::None,
        Some("orange") => FlagColor::Orange,
        Some("green") => FlagColor::Green,
        Some("blue") => FlagColor::Blue,
        Some("purple") => FlagColor::Purple,
        _ => FlagColor::Red,
    }
}

#[tauri::command]
pub fn flag_color_get(state: State<'_, Arc<AppState>>) -> CmdResult<FlagColor> {
    let v = db(&state)?
        .run(|c| store::get_setting(c, FLAG_COLOR_KEY))
        .map_err(|e| e.to_string())?;
    Ok(flag_color_from(v.as_deref()))
}

/// Unbekannte Werte lehnt schon die Deserialisierung ab.
#[tauri::command]
pub fn flag_color_set(state: State<'_, Arc<AppState>>, color: FlagColor) -> CmdResult<FlagColor> {
    db(&state)?
        .run(|c| store::set_setting(c, FLAG_COLOR_KEY, color.as_str()))
        .map_err(|e| e.to_string())?;
    Ok(color)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arbeitszeit_nur_gueltige_werte() {
        let std = WorkHours::default();
        assert_eq!(
            (std.start, std.end, std.days.clone()),
            (480, 1020, vec![1, 2, 3, 4, 5])
        );
        assert!(std.enabled && std.valid());
        assert_eq!(work_hours_from(None), std);
        let ok = r#"{"enabled":false,"start":420,"end":960,"days":[1,3,5]}"#;
        assert_eq!(
            work_hours_from(Some(ok)),
            WorkHours {
                enabled: false,
                start: 420,
                end: 960,
                days: vec![1, 3, 5]
            }
        );
        // Ungültig oder fremd: Standard.
        for bad in [
            "",
            "kein json",
            r#"{"enabled":true,"start":600,"end":600,"days":[1]}"#,
            r#"{"enabled":true,"start":900,"end":480,"days":[1]}"#,
            r#"{"enabled":true,"start":0,"end":1441,"days":[1]}"#,
            r#"{"enabled":true,"start":480,"end":1020,"days":[0]}"#,
            r#"{"enabled":true,"start":480,"end":1020,"days":[8]}"#,
            r#"{"enabled":true,"start":480,"end":1020,"days":[1,1]}"#,
            r#"{"enabled":true,"start":480,"end":1020,"days":[1,2,3,4,5,6,7,1]}"#,
            r#"{"enabled":true,"start":480,"end":1020,"days":[1],"x":1}"#,
            r#"{"enabled":true,"start":-1,"end":1020,"days":[1]}"#,
        ] {
            assert_eq!(work_hours_from(Some(bad)), std, "{bad}");
        }
        // Ganzer Tag und keine Arbeitstage sind gültig.
        assert!(
            WorkHours {
                enabled: true,
                start: 0,
                end: 1440,
                days: vec![]
            }
            .valid()
        );
    }

    #[test]
    fn markiert_farbe_nur_zulaessige_werte() {
        assert_eq!(flag_color_from(None), FlagColor::Red);
        for bad in ["", "Red", "pink", "#ff0000", "red;", "var(--x)"] {
            assert_eq!(flag_color_from(Some(bad)), FlagColor::Red, "{bad}");
        }
        for c in [
            FlagColor::None,
            FlagColor::Red,
            FlagColor::Orange,
            FlagColor::Green,
            FlagColor::Blue,
            FlagColor::Purple,
        ] {
            assert_eq!(flag_color_from(Some(c.as_str())), c);
            let json = serde_json::to_string(&c).unwrap();
            assert_eq!(json, format!("\"{}\"", c.as_str()));
            assert_eq!(serde_json::from_str::<FlagColor>(&json).unwrap(), c);
        }
        for bad in ["\"pink\"", "\"Red\"", "\"#ff0000\"", "1", "null"] {
            assert!(serde_json::from_str::<FlagColor>(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn kalenderansicht_nur_zulaessige_werte() {
        assert_eq!(calendar_view_from(None), CalendarView::Month);
        assert_eq!(calendar_view_from(Some("month")), CalendarView::Month);
        assert_eq!(calendar_view_from(Some("week")), CalendarView::Week);
        assert_eq!(calendar_view_from(Some(" day ")), CalendarView::Day);
        for bad in ["", "Week", "year", "agenda", "1", "monthly"] {
            assert_eq!(calendar_view_from(Some(bad)), CalendarView::Month, "{bad}");
        }
        for v in [CalendarView::Month, CalendarView::Week, CalendarView::Day] {
            assert_eq!(calendar_view_from(Some(v.as_str())), v);
            let json = serde_json::to_string(&v).unwrap();
            assert_eq!(json, format!("\"{}\"", v.as_str()));
            assert_eq!(serde_json::from_str::<CalendarView>(&json).unwrap(), v);
        }
        for bad in ["\"year\"", "\"Month\"", "1", "null", "\"\""] {
            assert!(serde_json::from_str::<CalendarView>(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn verweildauer_nur_zulaessige_werte() {
        assert_eq!(read_after_from(None), 3);
        assert_eq!(read_after_from(Some("1")), 1);
        assert_eq!(read_after_from(Some("5")), 5);
        for bad in ["0", "4", "10", "-1", "", "1.5", "abc", "99999999999"] {
            assert_eq!(read_after_from(Some(bad)), READ_AFTER_DEFAULT, "{bad}");
        }
    }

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
