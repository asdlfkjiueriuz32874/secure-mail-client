//! Erkennt, ob der Bildschirm des Systems gesperrt ist.
//!
//! Die App fragt den Zustand regelmäßig ab (Polling). Das ist auf allen drei
//! Systemen ohne Fensterhandle oder Ereignisschleife möglich und robust gegen
//! verpasste Ereignisse.
//!
//! - Linux: `LockedHint` der logind-Sitzung und `GetActive` des
//!   Bildschirmschoners (freedesktop bzw. GNOME) über D-Bus.
//! - macOS: `CGSSessionScreenIsLocked` aus `CGSessionCopyCurrentDictionary`.
//! - Windows: Der Eingabe-Desktop ist während der Sperre nicht erreichbar
//!   (`OpenInputDesktop`/`SwitchDesktop`). Das gilt auch für UAC-Abfragen;
//!   dann wird vorsichtshalber ebenfalls gesperrt.

/// Fragt den Sperrzustand des Systems ab.
pub struct Monitor {
    #[cfg(target_os = "linux")]
    linux: linux::State,
}

impl Monitor {
    pub fn new() -> Self {
        Monitor {
            #[cfg(target_os = "linux")]
            linux: linux::State::default(),
        }
    }

    /// `Some(true)`: gesperrt, `Some(false)`: nicht gesperrt,
    /// `None`: Zustand nicht ermittelbar.
    pub fn is_locked(&mut self) -> Option<bool> {
        #[cfg(target_os = "linux")]
        {
            self.linux.is_locked()
        }
        #[cfg(target_os = "macos")]
        {
            macos::is_locked()
        }
        #[cfg(target_os = "windows")]
        {
            windows::is_locked()
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
        {
            None
        }
    }
}

impl Default for Monitor {
    fn default() -> Self {
        Self::new()
    }
}

/// Fasst mehrere Quellen zusammen: eine meldet „gesperrt“ → gesperrt.
pub fn combine(values: &[Option<bool>]) -> Option<bool> {
    if values.contains(&Some(true)) {
        Some(true)
    } else if values.iter().any(Option::is_some) {
        Some(false)
    } else {
        None
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::time::Duration;

    use dbus::blocking::Connection;
    use dbus::blocking::stdintf::org_freedesktop_dbus::Properties;

    const TIMEOUT: Duration = Duration::from_millis(500);

    #[derive(Default)]
    pub struct State {
        system: Option<Connection>,
        session: Option<Connection>,
    }

    impl State {
        pub fn is_locked(&mut self) -> Option<bool> {
            let logind = self.logind_locked_hint();
            let fdo = self.screensaver(
                "org.freedesktop.ScreenSaver",
                "/org/freedesktop/ScreenSaver",
            );
            let gnome = self.screensaver("org.gnome.ScreenSaver", "/org/gnome/ScreenSaver");
            super::combine(&[logind, fdo, gnome])
        }

        fn logind_locked_hint(&mut self) -> Option<bool> {
            if self.system.is_none() {
                self.system = Connection::new_system().ok();
            }
            let proxy = self.system.as_ref()?.with_proxy(
                "org.freedesktop.login1",
                "/org/freedesktop/login1/session/auto",
                TIMEOUT,
            );
            match proxy.get::<bool>("org.freedesktop.login1.Session", "LockedHint") {
                Ok(v) => Some(v),
                Err(_) => {
                    self.system = None;
                    None
                }
            }
        }

        fn screensaver(&mut self, dest: &'static str, path: &'static str) -> Option<bool> {
            if self.session.is_none() {
                self.session = Connection::new_session().ok();
            }
            let proxy = self.session.as_ref()?.with_proxy(dest, path, TIMEOUT);
            proxy
                .method_call::<(bool,), _, _, _>(dest, "GetActive", ())
                .ok()
                .map(|(active,)| active)
        }
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use core_foundation::base::{CFType, TCFType};
    use core_foundation::boolean::CFBoolean;
    use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
    use core_foundation::string::CFString;

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGSessionCopyCurrentDictionary() -> CFDictionaryRef;
    }

    pub fn is_locked() -> Option<bool> {
        // SAFETY: Die Funktion hat keine Parameter und gibt ein eigenes
        // (Create-Regel) Dictionary oder NULL zurück.
        let raw = unsafe { CGSessionCopyCurrentDictionary() };
        if raw.is_null() {
            return None;
        }
        // SAFETY: `raw` ist nicht NULL und gehört nach der Create-Regel uns.
        let dict: CFDictionary<CFString, CFType> =
            unsafe { CFDictionary::wrap_under_create_rule(raw) };
        let key = CFString::from_static_string("CGSSessionScreenIsLocked");
        match dict.find(&key) {
            Some(v) => v.downcast::<CFBoolean>().map(bool::from),
            None => Some(false),
        }
    }
}

#[cfg(target_os = "windows")]
mod windows {
    use windows_sys::Win32::System::StationsAndDesktops::{
        CloseDesktop, DESKTOP_SWITCHDESKTOP, OpenInputDesktop, SwitchDesktop,
    };

    pub fn is_locked() -> Option<bool> {
        // SAFETY: Reine Win32-Aufrufe ohne Zeiger-Parameter; das Handle wird
        // nur bei Erfolg verwendet und wieder geschlossen.
        unsafe {
            let desk = OpenInputDesktop(0, 0, DESKTOP_SWITCHDESKTOP);
            if desk.is_null() {
                return Some(true);
            }
            let ok = SwitchDesktop(desk);
            CloseDesktop(desk);
            Some(ok == 0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combine_rules() {
        assert_eq!(combine(&[None, None]), None);
        assert_eq!(combine(&[Some(false), None]), Some(false));
        assert_eq!(combine(&[Some(false), Some(true)]), Some(true));
        assert_eq!(combine(&[None, Some(true)]), Some(true));
    }

    #[test]
    fn abfrage_stuerzt_nicht_ab() {
        // In der CI gibt es meist keine grafische Sitzung; das Ergebnis ist
        // dann `None` oder `Some(false)`, aber nie ein Absturz.
        let mut m = Monitor::new();
        let _ = m.is_locked();
    }
}
