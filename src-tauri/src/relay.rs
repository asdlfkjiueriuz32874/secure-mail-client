//! Relay-Einstellung (WebSocket-Tunnel für alle Verbindungen).
//!
//! - `relay.json` im Konfigurationsordner der App (außerhalb des Tresors,
//!   nur vom Kern geschrieben): eingeschaltet, Adresse, optionaler Pin. So
//!   gilt die Einstellung schon vor dem Entsperren (gesperrte Mail-Meldung).
//! - Das Token liegt im Schlüsselbund, gebunden an die Relay-Adresse. Ohne
//!   Schlüsselbund bleibt es nur bis zum Beenden im Arbeitsspeicher.
//! - Ist der Relay eingeschaltet, aber nicht nutzbar (Token fehlt, Datei
//!   ungültig), sind alle Verbindungen gesperrt; es wird nie direkt verbunden.
//! - Status: `relay-status`-Ereignis bei jeder Änderung; Prüfung alle 60 s.
//! - Gesperrt (`locked`, #142): Nach dem Anwenden der Konfiguration vom
//!   Relay lässt sich der Relay nicht mehr ausschalten und die Adresse nicht
//!   mehr ändern. Eine Datei mit `locked` gilt immer als eingeschaltet.
//! - Zusätzlich (#169): Gesperrt bleibt auch der Schlüssel-Pin, und das Token
//!   lässt sich nicht entfernen. Änderbar ist nur das Token: Ein neues wird
//!   erst übernommen, wenn der Relay es bestätigt (Prüfung des Tunnels und
//!   eine les- bzw. entschlüsselbare Konfiguration für dieses Token). Bis
//!   dahin bleibt das bisherige Token aktiv; bei einem Fehler ändert sich
//!   nichts.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use mailkern::credentials::CredentialStore;
use mailkern::credentials::{CredentialKey, SystemKeyring};
use mailkern::relay::{self, Mode, RelayConfig, RelayStatus};
use mailkern::tls::Trust;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};
use zeroize::Zeroizing;

use crate::{AppState, CmdResult};

const FILE: &str = "relay.json";
const MAX_FILE: usize = 4096;
/// Abstand der Erreichbarkeitsprüfung.
pub const PROBE_EVERY: Duration = Duration::from_secs(60);
const STATUS_TICK: Duration = Duration::from_secs(2);
pub const EVENT: &str = "relay-status";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct RelayFile {
    pub enabled: bool,
    pub url: String,
    pub pin: Option<String>,
    /// Durch die angewendete Konfiguration vom Relay festgelegt (#142).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub locked: bool,
}

/// Liest `relay.json`. `Err` heißt: vorhanden, aber unlesbar oder ungültig.
pub fn load(dir: &Path) -> Result<Option<RelayFile>, ()> {
    match std::fs::read(dir.join(FILE)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(()),
        Ok(d) if d.len() > MAX_FILE => Err(()),
        Ok(d) => serde_json::from_slice(&d).map(Some).map_err(|_| ()),
    }
}

/// Schreibt `relay.json` atomar.
pub fn store(dir: &Path, f: &RelayFile) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!("{FILE}.tmp"));
    let data = serde_json::to_vec_pretty(f).map_err(std::io::Error::other)?;
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, dir.join(FILE))
}

/// Ermittelt die Einstellung aus Datei und Token. Ungültig oder ohne Token
/// heißt gesperrt, nie direkt.
pub fn mode_for(
    file: Result<Option<RelayFile>, ()>,
    token: impl FnOnce(&relay::Url) -> Option<Zeroizing<String>>,
    trust: &Trust,
) -> Mode {
    let f = match file {
        Ok(None) => return Mode::Direct,
        Ok(Some(f)) if !f.enabled && !f.locked => return Mode::Direct,
        Ok(Some(f)) => f,
        Err(()) => return Mode::Blocked("Relay-Einstellung ist ungültig"),
    };
    let Ok(url) = relay::parse_url(&f.url) else {
        return Mode::Blocked("Relay-Einstellung ist ungültig");
    };
    let Some(t) = token(&url) else {
        return Mode::Blocked("Relay-Token fehlt");
    };
    match RelayConfig::new(url.as_str(), &t, f.pin.as_deref(), trust.clone()) {
        Ok(c) => Mode::Relay(Arc::new(c)),
        Err(_) => Mode::Blocked("Relay-Einstellung ist ungültig"),
    }
}

pub(crate) fn keyring_token(url: &relay::Url) -> Option<Zeroizing<String>> {
    if !SystemKeyring::available() {
        return None;
    }
    SystemKeyring
        .load(&CredentialKey::relay(url))
        .ok()
        .flatten()
}

/// Beim Start: Einstellung laden und setzen (vor jeder Verbindung).
pub fn init(app: &AppHandle, trust: &Trust) {
    let file = match app.path().app_config_dir() {
        Ok(dir) => load(&dir),
        Err(_) => Ok(None),
    };
    relay::set_mode(mode_for(file, keyring_token, trust));
}

/// Hält die Anzeige aktuell und prüft den Relay regelmäßig.
pub fn spawn_monitor(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut last: Option<RelayStatus> = None;
        let mut since_probe = PROBE_EVERY;
        loop {
            if since_probe >= PROBE_EVERY {
                since_probe = Duration::ZERO;
                let _ = relay::probe_current().await;
            }
            let now = relay::status();
            if last.as_ref() != Some(&now) {
                let _ = app.emit(EVENT, &now);
                last = Some(now);
            }
            tokio::time::sleep(STATUS_TICK).await;
            since_probe += STATUS_TICK;
        }
    });
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RelaySettings {
    pub enabled: bool,
    pub url: String,
    pub pin: Option<String>,
    /// Für diese Adresse liegt ein Token vor (Schlüsselbund oder Sitzung).
    pub has_token: bool,
    /// Das Token liegt im Schlüsselbund (sonst nur bis zum Beenden).
    pub token_stored: bool,
    /// Vom Relay-Betreiber festgelegt: nicht abschaltbar, Adresse fest.
    pub locked: bool,
}

pub(crate) fn config_dir(app: &AppHandle) -> CmdResult<std::path::PathBuf> {
    app.path()
        .app_config_dir()
        .map_err(|_| "Konfigurationsordner nicht verfügbar".to_owned())
}

fn require_unlocked(state: &AppState) -> CmdResult<()> {
    if state.vault().is_some_and(|v| v.is_unlocked()) {
        Ok(())
    } else {
        Err("Gesperrt".into())
    }
}

/// Asynchron: Der Schlüsselbund kann blockieren (Systemabfrage) und darf
/// den Hauptthread nicht anhalten.
#[tauri::command]
pub async fn relay_get(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
) -> CmdResult<RelaySettings> {
    require_unlocked(&state)?;
    let f = load(&config_dir(&app)?).ok().flatten().unwrap_or_default();
    let in_use = match relay::mode() {
        Mode::Relay(c) => Some(c.url().as_str().to_owned()),
        _ => None,
    };
    let url = relay::parse_url(&f.url).ok();
    let token_stored = url.as_ref().is_some_and(|u| keyring_token(u).is_some());
    let has_token = token_stored || (in_use.is_some() && in_use == url.map(|u| u.to_string()));
    Ok(RelaySettings {
        enabled: f.enabled || f.locked,
        url: f.url,
        pin: f.pin,
        has_token,
        token_stored,
        locked: f.locked,
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RelayInput {
    pub enabled: bool,
    pub url: String,
    pub pin: Option<String>,
    /// Neues Token; leer heißt: vorhandenes Token behalten.
    pub token: Option<String>,
}

#[tauri::command]
pub async fn relay_set(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    input: RelayInput,
) -> CmdResult<RelayStatus> {
    require_unlocked(&state)?;
    let dir = config_dir(&app)?;
    let pin = input
        .pin
        .filter(|p| !p.trim().is_empty())
        .map(|p| p.trim().to_owned());
    let token = input.token.filter(|t| !t.is_empty()).map(Zeroizing::new);
    let locked = check_locked(&load(&dir), input.enabled, &input.url)?;
    if !input.enabled && input.url.trim().is_empty() {
        store(&dir, &RelayFile::default())
            .map_err(|_| "Einstellung nicht gespeichert".to_owned())?;
        relay::set_mode(Mode::Direct);
        return Ok(relay::status());
    }
    let url = relay::parse_url(&input.url).map_err(|e| e.to_string())?;
    if let Some(p) = &pin {
        relay::parse_pin(p).map_err(|e| e.to_string())?;
    }
    if locked {
        // #169: Pin fest; nur ein vom Relay bestätigtes neues Token.
        check_locked_pin(&load(&dir), pin.as_deref())?;
        let Some(t) = &token else {
            return Ok(relay::status());
        };
        relay::check_token(t).map_err(|e| e.to_string())?;
        let candidate = RelayConfig::new(url.as_str(), t, pin.as_deref(), state.trust.clone())
            .map_err(|e| e.to_string())?;
        validate_token(&state, &candidate).await?;
    }
    // Token: neu, aus dem Schlüsselbund oder aus der laufenden Sitzung
    // (nur für dieselbe Adresse).
    let token = match token {
        Some(t) => {
            relay::check_token(&t).map_err(|e| e.to_string())?;
            if SystemKeyring::available() {
                SystemKeyring
                    .store(&CredentialKey::relay(&url), &t)
                    .map_err(|e| e.to_string())?;
            }
            Some(t)
        }
        None => keyring_token(&url).or_else(|| match relay::mode() {
            Mode::Relay(c) if c.url() == &url => Some(Zeroizing::new(c.token().to_owned())),
            _ => None,
        }),
    };
    if input.enabled && token.is_none() {
        return Err("Bitte das Relay-Token angeben.".into());
    }
    let file = RelayFile {
        enabled: input.enabled,
        url: url.to_string(),
        pin,
        locked,
    };
    store(&dir, &file).map_err(|_| "Einstellung nicht gespeichert".to_owned())?;
    relay::set_mode(mode_for(Ok(Some(file)), |_| token, &state.trust));
    if input.enabled {
        let _ = relay::probe_current().await;
    }
    let st = relay::status();
    let _ = app.emit(EVENT, &st);
    Ok(st)
}

/// Entfernt das Token dieser Adresse aus dem Schlüsselbund. Ist der Relay
/// eingeschaltet, sind danach alle Verbindungen gesperrt.
#[tauri::command]
pub async fn relay_forget_token(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
) -> CmdResult<RelayStatus> {
    require_unlocked(&state)?;
    // #169: Festgelegt (oder Datei unlesbar): Token nicht entfernbar. Der
    // Remote-Wipe „all“ nutzt `forget_token` direkt.
    if !may_forget(&load(&config_dir(&app)?)) {
        return Err(LOCKED_TOKEN_MSG.into());
    }
    forget_token(&app, &state.trust)
}

/// Darf der Nutzer das Token entfernen? Nicht bei festgelegtem Relay und
/// nicht bei unlesbarer Datei (nie still lockern).
fn may_forget(current: &Result<Option<RelayFile>, ()>) -> bool {
    matches!(
        current,
        Ok(None) | Ok(Some(RelayFile { locked: false, .. }))
    )
}

/// Meldung, wenn das Token bei festgelegtem Relay entfernt werden soll.
pub const LOCKED_TOKEN_MSG: &str = "Der Relay ist durch die Konfiguration vom Relay festgelegt: Das Token lässt sich nicht entfernen, nur durch ein neues, vom Relay bestätigtes ersetzen.";

/// Meldung, wenn bei festgelegtem Relay der Schlüssel-Pin geändert werden soll.
pub const LOCKED_PIN_MSG: &str = "Der Relay ist durch die Konfiguration vom Relay festgelegt: Der Schlüssel-Pin lässt sich nicht ändern.";

/// Gesperrt (#169): Der Schlüssel-Pin bleibt, wie er ist (gleich nach
/// Normalisierung; Groß-/Kleinschreibung und Trennzeichen egal).
fn check_locked_pin(current: &Result<Option<RelayFile>, ()>, pin: Option<&str>) -> CmdResult<()> {
    let norm = |p: Option<&str>| p.and_then(|p| relay::parse_pin(p).ok());
    let cur = match current {
        Ok(Some(f)) => f.pin.as_deref(),
        Ok(None) => None,
        // Unlesbare Datei: nie still lockern.
        Err(()) => return Err(LOCKED_PIN_MSG.into()),
    };
    if norm(cur) == norm(pin) && cur.is_some() == pin.is_some() {
        Ok(())
    } else {
        Err(LOCKED_PIN_MSG.into())
    }
}

/// Prüft ein neues Token beim Relay, bevor es übernommen wird (#169): Der
/// Tunnel nimmt es an (Probe), und `GET /v1/config` liefert für dieses
/// Token eine les- bzw. entschlüsselbare Konfiguration (keine
/// Wipe-Anweisung). Sonst Fehler; das bisherige Token bleibt aktiv.
async fn validate_token(state: &AppState, cfg: &RelayConfig) -> CmdResult<()> {
    crate::cancellable(state, relay::probe_candidate(cfg))
        .await
        .map_err(|e| format!("Der Relay hat das neue Token nicht bestätigt ({e}). Das bisherige Token bleibt aktiv."))?;
    let data = crate::cancellable(state, relay::fetch_config(cfg)).await.map_err(|e| {
        format!("Für das neue Token liefert der Relay keine Konfiguration ({e}). Das bisherige Token bleibt aktiv.")
    })?;
    match mailkern::autoconfig::parse_fetched(&data, cfg.token()) {
        Ok(mailkern::autoconfig::Fetched::Config(_)) => Ok(()),
        Ok(
            mailkern::autoconfig::Fetched::Wipe(_) | mailkern::autoconfig::Fetched::SealedWipe(_),
        ) => Err(
            "Für das neue Token liegt eine Lösch-Anweisung vor; es wird nicht übernommen. Das bisherige Token bleibt aktiv."
                .into(),
        ),
        Err(e) => Err(format!(
            "Die Konfiguration für das neue Token ist nicht lesbar ({e}). Das bisherige Token bleibt aktiv."
        )),
    }
}

/// Gesperrt (#142): nicht ausschalten, Adresse nicht ändern. Eine
/// unlesbare Datei gilt ebenfalls als gesperrt (nie still lockern); dann ist
/// nur Einschalten mit neuer Adresse möglich, die Sperre bleibt. Gibt zurück,
/// ob die neue Datei gesperrt bleibt.
fn check_locked(
    current: &Result<Option<RelayFile>, ()>,
    enabled: bool,
    url: &str,
) -> CmdResult<bool> {
    let locked = match current {
        Ok(Some(f)) => f.locked,
        Ok(None) => false,
        Err(()) => true,
    };
    if locked {
        let same_url = match (current, relay::parse_url(url)) {
            (Ok(Some(f)), Ok(u)) => relay::parse_url(&f.url).is_ok_and(|c| c == u),
            (Err(()), Ok(_)) => true,
            _ => false,
        };
        if !enabled || !same_url {
            return Err(LOCKED_MSG.into());
        }
    }
    Ok(locked)
}

/// Meldung, wenn der Relay festgelegt ist.
pub const LOCKED_MSG: &str = "Der Relay ist durch die Konfiguration vom Relay festgelegt: Er lässt sich nicht ausschalten und die Adresse nicht ändern.";

/// Nach dem Anwenden der Konfiguration vom Relay: einschalten und
/// festlegen (#142). Die Adresse bleibt, wie sie ist.
pub(crate) fn lock(app: &AppHandle) -> CmdResult<()> {
    let dir = config_dir(app)?;
    let mut f = load(&dir)
        .map_err(|_| "Relay-Einstellung ist ungültig.".to_owned())?
        .ok_or_else(|| "Relay-Einstellung fehlt.".to_owned())?;
    if f.enabled && f.locked {
        return Ok(());
    }
    f.enabled = true;
    f.locked = true;
    store(&dir, &f).map_err(|_| "Einstellung nicht gespeichert".to_owned())
}

/// Remote-Wipe „all“: Relay-Einstellung zurücksetzen (Gerät wie neu).
pub(crate) fn reset(app: &AppHandle) {
    if let Ok(dir) = config_dir(app) {
        let _ = store(&dir, &RelayFile::default());
    }
    relay::set_mode(Mode::Direct);
    let _ = app.emit(EVENT, &relay::status());
}

/// Token aus dem Schlüsselbund entfernen und alle Relay-Verbindungen
/// sperren (auch beim Remote-Wipe „all“).
pub(crate) fn forget_token(app: &AppHandle, trust: &Trust) -> CmdResult<RelayStatus> {
    let file = load(&config_dir(app)?);
    if let Ok(Some(f)) = &file
        && let Ok(url) = relay::parse_url(&f.url)
        && SystemKeyring::available()
    {
        SystemKeyring
            .remove(&CredentialKey::relay(&url))
            .map_err(|e| e.to_string())?;
    }
    relay::set_mode(mode_for(file, |_| None, trust));
    let st = relay::status();
    let _ = app.emit(EVENT, &st);
    Ok(st)
}

#[tauri::command]
pub fn relay_status() -> RelayStatus {
    relay::status()
}

#[tauri::command]
pub async fn relay_probe(app: AppHandle) -> RelayStatus {
    let _ = relay::probe_current().await;
    let st = relay::status();
    let _ = app.emit(EVENT, &st);
    st
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token() -> Option<Zeroizing<String>> {
        Some(Zeroizing::new(
            format!("{:x}{:x}", std::process::id(), 0xdead_beef_u64).repeat(3),
        ))
    }

    #[test]
    fn ohne_datei_oder_aus_direkt() {
        assert!(matches!(
            mode_for(Ok(None), |_| token(), &Trust::Platform),
            Mode::Direct
        ));
        let f = RelayFile {
            enabled: false,
            url: "wss://relay.example.org".into(),
            pin: None,
            locked: false,
        };
        assert!(matches!(
            mode_for(Ok(Some(f)), |_| token(), &Trust::Platform),
            Mode::Direct
        ));
    }

    #[test]
    fn eingeschaltet_ohne_token_oder_ungueltig_gesperrt() {
        let f = RelayFile {
            enabled: true,
            url: "wss://relay.example.org".into(),
            pin: None,
            locked: false,
        };
        assert!(matches!(
            mode_for(Ok(Some(f.clone())), |_| None, &Trust::Platform),
            Mode::Blocked(_)
        ));
        assert!(matches!(
            mode_for(Err(()), |_| token(), &Trust::Platform),
            Mode::Blocked(_)
        ));
        let mut g = f.clone();
        g.url = "ws://relay.example.org".into();
        assert!(matches!(
            mode_for(Ok(Some(g)), |_| token(), &Trust::Platform),
            Mode::Blocked(_)
        ));
        let mut g = f.clone();
        g.pin = Some("kaputt".into());
        assert!(matches!(
            mode_for(Ok(Some(g)), |_| token(), &Trust::Platform),
            Mode::Blocked(_)
        ));
        assert!(matches!(
            mode_for(Ok(Some(f)), |_| token(), &Trust::Platform),
            Mode::Relay(_)
        ));
    }

    #[test]
    fn datei_lesen_und_schreiben() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(load(d.path()), Ok(None));
        let f = RelayFile {
            enabled: true,
            url: "wss://relay.example.org/v1/tunnel".into(),
            pin: None,
            locked: false,
        };
        store(d.path(), &f).unwrap();
        assert_eq!(load(d.path()), Ok(Some(f)));
        std::fs::write(d.path().join(FILE), b"{\"enabled\":true,\"token\":\"x\"}").unwrap();
        assert_eq!(load(d.path()), Err(()));
        std::fs::write(d.path().join(FILE), vec![b' '; MAX_FILE + 1]).unwrap();
        assert_eq!(load(d.path()), Err(()));
    }

    // #142: Eine festgelegte Einstellung gilt immer als eingeschaltet, auch
    // wenn „enabled“ von Hand auf false gesetzt wurde.
    #[test]
    fn festgelegt_nie_direkt() {
        let f = RelayFile {
            enabled: false,
            url: "wss://relay.example.org".into(),
            pin: None,
            locked: true,
        };
        assert!(matches!(
            mode_for(Ok(Some(f.clone())), |_| token(), &Trust::Platform),
            Mode::Relay(_)
        ));
        assert!(matches!(
            mode_for(Ok(Some(f.clone())), |_| None, &Trust::Platform),
            Mode::Blocked(_)
        ));
        let d = tempfile::tempdir().unwrap();
        store(d.path(), &f).unwrap();
        let text = std::fs::read_to_string(d.path().join(FILE)).unwrap();
        assert!(text.contains("\"locked\": true"), "{text}");
        assert_eq!(load(d.path()), Ok(Some(f)));
        // Nicht festgelegt: Feld fehlt in der Datei (ältere Fassungen lesen sie weiter).
        let g = RelayFile {
            enabled: true,
            url: "wss://relay.example.org".into(),
            pin: None,
            locked: false,
        };
        store(d.path(), &g).unwrap();
        assert!(
            !std::fs::read_to_string(d.path().join(FILE))
                .unwrap()
                .contains("locked")
        );
    }

    #[test]
    fn festgelegt_nicht_abschaltbar() {
        let f = RelayFile {
            enabled: true,
            url: "wss://relay.example.org/v1/tunnel".into(),
            pin: None,
            locked: true,
        };
        let cur = Ok(Some(f.clone()));
        // Gleiche Adresse (auch ohne Pfad), eingeschaltet: erlaubt, bleibt gesperrt.
        assert_eq!(
            check_locked(&cur, true, "wss://relay.example.org"),
            Ok(true)
        );
        // Ausschalten, leere oder andere Adresse: abgelehnt.
        for (on, url) in [
            (false, "wss://relay.example.org"),
            (false, ""),
            (true, ""),
            (true, "wss://anderer.example.org"),
            (true, "kaputt"),
        ] {
            assert_eq!(
                check_locked(&cur, on, url),
                Err(LOCKED_MSG.into()),
                "{on} {url}"
            );
        }
        // Unlesbare Datei: nur einschalten, Sperre bleibt.
        assert_eq!(
            check_locked(&Err(()), true, "wss://relay.example.org"),
            Ok(true)
        );
        assert!(check_locked(&Err(()), false, "").is_err());
        // Nicht gesperrt: alles frei.
        let mut g = f;
        g.locked = false;
        assert_eq!(check_locked(&Ok(Some(g)), false, ""), Ok(false));
        assert_eq!(check_locked(&Ok(None), false, ""), Ok(false));
    }

    /// #169: Festgelegt bleibt der Pin; Token nicht entfernbar.
    #[test]
    fn festgelegt_pin_fest_token_nicht_entfernbar() {
        let pin = "AA".repeat(32);
        let f = RelayFile {
            enabled: true,
            url: "wss://relay.example.org".into(),
            pin: Some(pin.clone()),
            locked: true,
        };
        let cur = Ok(Some(f.clone()));
        assert_eq!(check_locked_pin(&cur, Some(&pin)), Ok(()));
        // Gleich nach Normalisierung (Kleinschreibung) zählt als unverändert.
        assert_eq!(check_locked_pin(&cur, Some(&pin.to_lowercase())), Ok(()));
        for other in [None, Some("BB".repeat(32)), Some("kaputt".to_owned())] {
            assert_eq!(
                check_locked_pin(&cur, other.as_deref()),
                Err(LOCKED_PIN_MSG.into()),
                "{other:?}"
            );
        }
        let ohne = Ok(Some(RelayFile {
            pin: None,
            ..f.clone()
        }));
        assert_eq!(check_locked_pin(&ohne, None), Ok(()));
        assert_eq!(
            check_locked_pin(&ohne, Some(&pin)),
            Err(LOCKED_PIN_MSG.into())
        );
        assert_eq!(check_locked_pin(&Err(()), None), Err(LOCKED_PIN_MSG.into()));

        assert!(!may_forget(&cur));
        assert!(!may_forget(&Err(())));
        assert!(may_forget(&Ok(None)));
        assert!(may_forget(&Ok(Some(RelayFile { locked: false, ..f }))));
    }
}
