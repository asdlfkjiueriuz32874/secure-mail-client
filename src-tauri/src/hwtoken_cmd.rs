//! Hardware-Token (FIDO2 hmac-secret, PIN Pflicht) als Entsperr-Faktor.
//!
//! - macOS/Linux: PIN in der App, Gerät über USB/HID.
//! - Windows: über die Windows-WebAuthn-API ohne Administratorrechte; PIN und
//!   Berührung fragt Windows in eigenen Dialogen ab (`userVerification`
//!   required).
//! - Einrichten und Entfernen nur entsperrt und mit Master-Passwort.
//! - Entsperren: PIN eingeben, Token berühren. Das Master-Passwort bleibt
//!   immer gültig.
//! - PIN und Master-Passwort bleiben im Arbeitsspeicher (`Zeroizing`) und
//!   werden nie protokolliert. Gerätezugriffe laufen außerhalb des UI-Threads
//!   (Warten auf die Berührung).

use std::sync::Arc;

use serde::Serialize;
use tauri::{AppHandle, State};
use tresor::factor::{Info, Kind};
use zeroize::Zeroizing;

use crate::{AppState, CmdResult};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HwTokenStatus {
    factors: Vec<Info>,
    /// Namen der angesteckten FIDO2-Geräte (nicht unter Windows).
    present: Vec<String>,
    /// Windows: Gerätewahl, PIN und Berührung in Systemdialogen.
    system_dialog: bool,
}

/// Fenster der App für die Windows-Dialoge.
fn hwnd(app: &AppHandle) -> Option<isize> {
    #[cfg(windows)]
    {
        use tauri::Manager;
        app.get_webview_window("main")
            .and_then(|w| w.hwnd().ok())
            .map(|h| h.0 as isize)
    }
    #[cfg(not(windows))]
    {
        let _ = app;
        None
    }
}

fn err(e: hwtoken::Error) -> String {
    e.to_string()
}

async fn run<T: Send + 'static>(f: impl FnOnce() -> CmdResult<T> + Send + 'static) -> CmdResult<T> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|_| "Interner Fehler.".to_owned())?
}

/// Eingerichtete Faktoren und angesteckte Geräte (auch gesperrt).
#[tauri::command]
pub async fn hwtoken_status(state: State<'_, Arc<AppState>>) -> CmdResult<HwTokenStatus> {
    let presence = hwtoken::presence();
    let vault = state
        .vault()
        .ok_or_else(|| tresor::Error::NotFound.to_string())?;
    run(move || {
        Ok(HwTokenStatus {
            factors: vault
                .factors()
                .map_err(|e| e.to_string())?
                .into_iter()
                .filter(|f| f.kind == Kind::Fido2HmacSecret)
                .collect(),
            present: presence.names,
            system_dialog: presence.system_dialog,
        })
    })
    .await
}

/// Token einrichten: Master-Passwort, PIN des Tokens, zweimal berühren.
#[tauri::command]
pub async fn hwtoken_add(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    password: String,
    pin: String,
    label: String,
) -> CmdResult<Info> {
    let (password, pin) = (Zeroizing::new(password), Zeroizing::new(pin));
    let vault = state
        .vault()
        .ok_or_else(|| tresor::Error::Locked.to_string())?;
    if !vault.is_unlocked() {
        return Err(tresor::Error::Locked.to_string());
    }
    // Passwort vor dem Gerät prüfen: keine unnötige Kennung auf dem Token.
    let v2 = Arc::clone(&vault);
    let pw2 = password.clone();
    run(move || v2.verify_password(&pw2).map_err(|e| e.to_string())).await?;
    let win = hwnd(&app);
    run(move || {
        let dev = hwtoken::open(win).map_err(err)?;
        let (req, out) = hwtoken::enroll(dev.as_ref(), &pin).map_err(err)?;
        vault
            .add_factor(&password, &req, &label, out.as_ref())
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub async fn hwtoken_remove(
    state: State<'_, Arc<AppState>>,
    password: String,
    id: String,
) -> CmdResult<()> {
    let password = Zeroizing::new(password);
    let vault = state
        .vault()
        .ok_or_else(|| tresor::Error::Locked.to_string())?;
    run(move || {
        vault
            .remove_factor(&password, &id)
            .map_err(|e| e.to_string())
    })
    .await
}

/// Entsperren mit dem angesteckten Token (PIN, Berührung). Probiert die
/// eingerichteten FIDO2-Faktoren der Reihe nach; das Gerät erkennt nur
/// seine eigene Kennung.
#[tauri::command]
pub async fn unlock_hwtoken(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    pin: String,
) -> CmdResult<()> {
    let pin = Zeroizing::new(pin);
    let vault = state
        .vault()
        .ok_or_else(|| tresor::Error::NotFound.to_string())?;
    let st = Arc::clone(&state);
    let win = hwnd(&app);
    let session = run(move || {
        let factors: Vec<Info> = vault
            .factors()
            .map_err(|e| e.to_string())?
            .into_iter()
            .filter(|f| f.kind == Kind::Fido2HmacSecret)
            .collect();
        if factors.is_empty() {
            return Err("Für diesen Tresor ist kein Hardware-Token eingerichtet.".into());
        }
        let dev = hwtoken::open(win).map_err(err)?;
        let mut last = hwtoken::Error::WrongToken;
        for f in factors {
            let req = vault.factor_request(&f.id).map_err(|e| e.to_string())?;
            match hwtoken::respond(dev.as_ref(), &req, &pin) {
                Ok(out) => {
                    let session = vault
                        .unlock_with_factor_session(&f.id, out.as_ref())
                        .map_err(|e| e.to_string())?;
                    crate::activate_session(&st, &vault, session)?;
                    // #177: rollierende Challenge (zweite Berührung). Scheitert
                    // sie (abgebrochen, Zeit abgelaufen), bleibt die bisherige
                    // Challenge gültig; die Entsperrung gilt trotzdem.
                    if let Ok(next) = vault.factor_roll_request(&f.id)
                        && let Ok(next_out) = hwtoken::respond(dev.as_ref(), &next, &pin)
                    {
                        let _ = vault.roll_factor(&f.id, out.as_ref(), &next, next_out.as_ref());
                    }
                    return Ok(session);
                }
                // Andere Kennung: nächster Faktor. PIN-Fehler sofort melden
                // (sonst zählt das Gerät mehrere Fehlversuche).
                Err(hwtoken::Error::WrongToken) => last = hwtoken::Error::WrongToken,
                Err(e) => return Err(err(e)),
            }
        }
        Err(err(last))
    })
    .await?;
    crate::after_unlock(app, &state, session);
    Ok(())
}
