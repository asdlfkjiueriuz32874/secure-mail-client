//! Symbol im Tray bzw. in der Menüleiste und Autostart (Konzept:
//! „Die App startet mit dem System und läuft im Tray bzw. in der
//! Menüleiste weiter“).
//!
//! - Fenster schließen blendet es aus; die App läuft weiter (Abgleich,
//!   Benachrichtigungen). Die Inaktivitätssperre gilt weiter; Abgleich im
//!   Hintergrund zählt nicht als Aktivität.
//! - Menü: Öffnen, Sperren, Beenden. Sperren wirkt wie der Sperrknopf.
//! - Autostart (Einstellung, Standard aus) startet die App ausgeblendet und
//!   wie jeder Start gesperrt (AGENTS.md Abschn. 7 „Autostart startet
//!   gesperrt“).
//! - Gibt es kein Tray (z. B. Linux ohne AppIndicator), beendet Schließen
//!   die App wie bisher.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_autostart::ManagerExt;

use crate::{AppState, CmdResult};

/// Startargument für den Autostart: ausgeblendet starten.
pub const HIDDEN_ARG: &str = "--ausgeblendet";

static TRAY_OK: AtomicBool = AtomicBool::new(false);

/// Ob ein Tray-Symbol läuft (dann blendet Schließen nur aus).
pub fn active() -> bool {
    TRAY_OK.load(Ordering::Relaxed)
}

pub fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

fn lock_now(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let Some(state) = app.try_state::<Arc<AppState>>() else {
            return;
        };
        let st = Arc::clone(&state);
        let _ = tauri::async_runtime::spawn_blocking(move || st.lock_all()).await;
        let _ = app.emit(
            crate::EVENT_LOCKED,
            crate::LockedEvent {
                reason: crate::LockReason::Manual,
            },
        );
    });
}

/// Legt das Tray-Symbol an. Fehler (kein Tray verfügbar) sind kein Abbruch.
pub fn init(app: &AppHandle) {
    let r = (|| -> tauri::Result<()> {
        let open = MenuItem::with_id(app, "oeffnen", "Öffnen", true, None::<&str>)?;
        let lock = MenuItem::with_id(app, "sperren", "Sperren", true, None::<&str>)?;
        let quit = MenuItem::with_id(app, "beenden", "Beenden", true, None::<&str>)?;
        let sep = PredefinedMenuItem::separator(app)?;
        let menu = Menu::with_items(app, &[&open, &lock, &sep, &quit])?;
        let mut b = TrayIconBuilder::with_id("haupt")
            .tooltip("Secure Mailclient")
            .menu(&menu)
            .show_menu_on_left_click(false)
            .on_menu_event(|app, e| match e.id.as_ref() {
                "oeffnen" => show_main(app),
                "sperren" => lock_now(app),
                "beenden" => app.exit(0),
                _ => {}
            })
            .on_tray_icon_event(|tray, e| {
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = e
                {
                    show_main(tray.app_handle());
                }
            });
        if let Some(icon) = app.default_window_icon() {
            b = b.icon(icon.clone());
        }
        b.build(app)?;
        Ok(())
    })();
    TRAY_OK.store(r.is_ok(), Ordering::Relaxed);
}

/// Ob die App mit dem System startet.
#[tauri::command]
pub fn autostart_get(app: AppHandle) -> CmdResult<bool> {
    app.autolaunch()
        .is_enabled()
        .map_err(|_| "Autostart ist auf diesem System nicht verfügbar.".to_owned())
}

/// Autostart ein- oder ausschalten. Die App startet dann ausgeblendet und
/// gesperrt.
#[tauri::command]
pub fn autostart_set(
    app: AppHandle,
    _state: State<'_, Arc<AppState>>,
    on: bool,
) -> CmdResult<bool> {
    let al = app.autolaunch();
    let r = if on { al.enable() } else { al.disable() };
    r.map_err(|_| "Autostart konnte nicht geändert werden.".to_owned())?;
    autostart_get(app)
}

/// Ob ein Tray-Symbol läuft (für den Hinweis in den Einstellungen).
#[tauri::command]
pub fn tray_available() -> bool {
    active()
}
