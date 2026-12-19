//! Remote-Wipe über den Relay (Feature 40, #139; PROTOCOL.md des Relay,
//! „Remote-Wipe“, Schema `smc-config.v2`).
//!
//! - Geprüft wird beim Entsperren und danach stündlich, nur entsperrt und
//!   nur mit Relay-Token, über dieselbe geprüfte Verbindung wie der Abruf
//!   der Konfiguration. Gelöscht wird nur auf eine vollständig geprüfte
//!   Anweisung (`autoconfig::parse_any`); Netzfehler, 401/404/5xx und jede
//!   andere Antwort löschen nichts.
//! - `managed`: die vom Relay bereitgestellten Mail- und DAV-Konten samt
//!   Schlüsselbund-Einträgen und lokalen Daten. `all`: alle Mail- und
//!   DAV-Konten samt Schlüsselbund-Einträgen, das Relay-Token, danach der
//!   Tresor wie bei „Master-Passwort vergessen“.
//! - Eine lokale Begrenzung des Umfangs gibt es nicht (Entscheidung des
//!   Inhabers 2026-12-08).
//! - Protokoll: `fernloeschung.json` im Konfigurationsordner (nur Zeit,
//!   Umfang, Anzahlen), damit es auch ein `all` überdauert.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use mailkern::autoconfig::{self, Fetched, WipeRecord, WipeScope};
use mailkern::relay;
use mailkern::store::{Db, VaultDb};
use serde::Serialize;
use tauri::{AppHandle, Emitter};

use crate::{AppState, CmdResult};

/// Ereignis an die Oberfläche nach einem Remote-Wipe.
pub const EVENT: &str = "relay-wipe";
/// Protokolldatei im Konfigurationsordner (außerhalb des Tresors).
pub const LOG_FILE: &str = "fernloeschung.json";
/// Abstand der Prüfungen im entsperrten Zustand.
const CHECK_EVERY: Duration = Duration::from_secs(60 * 60);
/// Versuche je Konto, falls gerade ein Abgleich läuft.
const DELETE_ATTEMPTS: u32 = 15;
const DELETE_PAUSE: Duration = Duration::from_secs(2);

/// Nur ein Wipe gleichzeitig (Entsperren und Takt können zusammenfallen).
static RUNNING: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct WipeEvent {
    scope: WipeScope,
    accounts: u32,
    dav: u32,
    failed: u32,
}

fn unlocked(state: &AppState) -> bool {
    state.vault().is_some_and(|v| v.is_unlocked())
}

/// Fragt den Relay nach einer Wipe-Anweisung und führt sie aus. Ohne
/// Relay-Adresse oder Token, gesperrt oder bei jedem Fehler: nichts.
pub(crate) async fn check(app: &AppHandle, state: &Arc<AppState>) {
    if !unlocked(state) {
        return;
    }
    let Ok(cfg) = crate::autoconfig::relay_config(app, state) else {
        return;
    };
    let Ok(data) = crate::cancellable(state, relay::fetch_config(&cfg)).await else {
        return;
    };
    if let Ok(Fetched::Wipe(scope)) = autoconfig::parse_fetched(&data, cfg.token()) {
        execute(app, state, scope).await;
    }
}

/// Stündliche Prüfung (die erste folgt beim Entsperren, `after_unlock`).
/// Zählt nicht als Aktivität für die Sperre.
pub(crate) fn spawn_timer(app: AppHandle, state: Arc<AppState>) {
    tauri::async_runtime::spawn(async move {
        let mut tick = tokio::time::interval(CHECK_EVERY);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        tick.tick().await;
        loop {
            tick.tick().await;
            check(&app, &state).await;
        }
    });
}

/// Löscht mit Wiederholung, falls gerade ein Abgleich desselben Kontos
/// läuft. `gone` meldet, ob das Konto inzwischen fehlt.
async fn delete_with_retry(
    state: &AppState,
    del: impl Fn(&AppState) -> CmdResult<()>,
    gone: impl Fn(&AppState) -> bool,
) -> bool {
    for _ in 0..DELETE_ATTEMPTS {
        if del(state).is_ok() || gone(state) {
            return true;
        }
        if !unlocked(state) {
            return false;
        }
        tokio::time::sleep(DELETE_PAUSE).await;
    }
    false
}

fn vault_db(state: &AppState) -> Option<VaultDb> {
    state.vault().and_then(VaultDb::new)
}

/// Führt die Anweisung aus, protokolliert und meldet sie der Oberfläche.
/// `managed` ohne (noch bestehende) verwaltete Konten tut nichts.
pub(crate) async fn execute(app: &AppHandle, state: &Arc<AppState>, scope: WipeScope) {
    if RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    run(app, state, scope).await;
    RUNNING.store(false, Ordering::SeqCst);
}

async fn run(app: &AppHandle, state: &Arc<AppState>, scope: WipeScope) {
    let Some(db) = vault_db(state) else {
        return;
    };
    let Ok(targets) = db.run(|c| autoconfig::wipe_targets(c, scope)) else {
        return;
    };
    if scope == WipeScope::Managed && targets.accounts.is_empty() && targets.dav.is_empty() {
        return;
    }
    // Nicht angewendete Konfiguration verwerfen.
    state.autoconfig.clear();
    let (mut accounts, mut dav, mut failed) = (0u32, 0u32, 0u32);
    for id in &targets.accounts {
        let ok = delete_with_retry(
            state,
            |s| crate::accounts::delete_account_impl(s, id),
            |s| {
                vault_db(s).is_some_and(|d| {
                    matches!(
                        d.run(|c| mailkern::account::get(c, id)),
                        Err(mailkern::Error::AccountNotFound)
                    )
                })
            },
        )
        .await;
        if ok { accounts += 1 } else { failed += 1 }
    }
    for id in &targets.dav {
        let ok = delete_with_retry(
            state,
            |s| crate::dav::dav_delete_account_impl(s, id),
            |s| {
                vault_db(s).is_some_and(|d| {
                    matches!(
                        d.run(|c| mailkern::dav::store::get_account(c, id)),
                        Err(mailkern::Error::AccountNotFound)
                    )
                })
            },
        )
        .await;
        if ok { dav += 1 } else { failed += 1 }
    }
    if let Some(d) = vault_db(state) {
        let _ = d.run(|c| autoconfig::prune_managed(c));
    }
    if let Ok(dir) = crate::relay::config_dir(app) {
        let _ = autoconfig::append_wipe_log(
            &dir.join(LOG_FILE),
            WipeRecord {
                at: now(),
                scope,
                accounts,
                dav,
                failed,
            },
        );
    }
    if scope == WipeScope::All {
        // Token entfernen (weitere Abfragen und Tunnel enden), dann den
        // Tresor löschen wie bei „Master-Passwort vergessen“.
        let _ = crate::relay::forget_token(app, &state.trust);
        // Festlegung (#142) aufheben: Das Gerät beginnt neu.
        crate::relay::reset(app);
        let st = Arc::clone(state);
        let _ = tauri::async_runtime::spawn_blocking(move || {
            st.lock_all();
            st.reset_vault()
        })
        .await;
        crate::notify::forget(app);
    } else {
        crate::notify::refresh(app);
    }
    let _ = app.emit(
        EVENT,
        WipeEvent {
            scope,
            accounts,
            dav,
            failed,
        },
    );
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or_default()
}

/// Protokoll der Remote-Wipes (neueste zuerst); auch gesperrt lesbar, da
/// ohne Inhalte.
#[tauri::command]
pub fn relay_wipe_log(app: AppHandle) -> CmdResult<Vec<WipeRecord>> {
    let dir = crate::relay::config_dir(&app)?;
    Ok(autoconfig::wipe_log(&dir.join(LOG_FILE)))
}
