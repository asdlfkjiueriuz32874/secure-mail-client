//! Remote-Wipe über den Relay (Feature 40, #139; PROTOCOL.md des Relay,
//! „Remote-Wipe“, Schema `smc-config.v2`).
//!
//! - Geprüft wird beim Entsperren und danach stündlich, nur entsperrt und
//!   nur mit Relay-Token, über dieselbe geprüfte Verbindung wie der Abruf
//!   der Konfiguration. Gelöscht wird nur auf eine vollständig geprüfte
//!   Anweisung (`autoconfig::parse_fetched`); Netzfehler, 401/404/5xx und jede
//!   andere Antwort löschen nichts.
//! - `managed`: die vom Relay bereitgestellten Mail- und DAV-Konten samt
//!   Schlüsselbund-Einträgen und lokalen Daten. `all`: alle Mail- und
//!   DAV-Konten samt Schlüsselbund-Einträgen, das Relay-Token, danach der
//!   Tresor wie bei „Master-Passwort vergessen“.
//! - #184 (Entscheidung Andreas 2026-12-20): Nur versiegelte Anweisungen
//!   (`smc-config.v4` mit `smc-config.v2` darin, mit Einmal-Kennung `id`).
//!   Jede Kennung wird höchstens einmal ausgeführt (Replay-Schutz über das
//!   Protokoll). Lokale Obergrenze des Umfangs (Einstellung, Standard
//!   „alles“); ein größerer Umfang wird abgelehnt und protokolliert.
//!   Fehler werden gemeldet: „vollständig gelöscht“ nur bei Erfolg.
//! - Vertrauensgrenze: Ein aktiver Relay-Betreiber kennt das Token und kann
//!   Anweisungen versiegeln; er ist für den Wipe voll vertrauenswürdig.
//! - Protokoll: `fernloeschung.json` im Konfigurationsordner (nur Zeit,
//!   Umfang, Anzahlen, Kennung), damit es auch ein `all` überdauert.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use mailkern::autoconfig::{self, Fetched, WipeEntry, WipeOrder, WipeRecord, WipeScope};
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
    /// Alles gelöscht (Konten; bei `all` auch Token und Tresor). #184.
    complete: bool,
    /// Bei `all`: Tresor gelöscht.
    vault_deleted: bool,
}

/// Ergebnis einer Ausführung (für den Aufrufer, #184).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// Nichts zu tun (keine verwalteten Konten, schon ausgeführt, läuft).
    Nothing,
    /// Umfang über der lokalen Grenze: nichts gelöscht.
    Refused,
    Done {
        complete: bool,
    },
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
    if let Ok(Fetched::SealedWipe(order)) = autoconfig::parse_fetched(&data, cfg.token()) {
        execute(app, state, order).await;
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
pub(crate) async fn execute(app: &AppHandle, state: &Arc<AppState>, order: WipeOrder) -> Outcome {
    if RUNNING.swap(true, Ordering::SeqCst) {
        return Outcome::Nothing;
    }
    let r = run(app, state, order).await;
    RUNNING.store(false, Ordering::SeqCst);
    r
}

fn log(app: &AppHandle, entry: WipeEntry) -> bool {
    crate::relay::config_dir(app)
        .and_then(|dir| {
            autoconfig::append_wipe_entry(&dir.join(LOG_FILE), entry)
                .map_err(|_| "Protokoll nicht schreibbar".to_owned())
        })
        .is_ok()
}

async fn run(app: &AppHandle, state: &Arc<AppState>, order: WipeOrder) -> Outcome {
    let scope = order.scope;
    // Replay-Schutz: jede Kennung nur einmal.
    let Ok(dir) = crate::relay::config_dir(app) else {
        return Outcome::Nothing;
    };
    if autoconfig::wipe_seen(&dir.join(LOG_FILE), &order.id) {
        return Outcome::Nothing;
    }
    let Some(db) = vault_db(state) else {
        return Outcome::Nothing;
    };
    // Lokale Obergrenze.
    let limit = db
        .run(|c| autoconfig::wipe_limit(c))
        .unwrap_or(autoconfig::WipeLimit::None);
    if !limit.allows(scope) {
        log(
            app,
            WipeEntry {
                record: WipeRecord {
                    at: now(),
                    scope,
                    accounts: 0,
                    dav: 0,
                    failed: 0,
                },
                id: Some(order.id),
                refused: true,
                complete: Some(false),
            },
        );
        return Outcome::Refused;
    }
    let Ok(targets) = db.run(|c| autoconfig::wipe_targets(c, scope)) else {
        return Outcome::Nothing;
    };
    if scope == WipeScope::Managed && targets.accounts.is_empty() && targets.dav.is_empty() {
        return Outcome::Nothing;
    }
    // Kennung vor dem Löschen festhalten: auch nach einem Abbruch wird die
    // Anweisung nie ein zweites Mal ausgeführt. Ohne Protokoll kein Wipe.
    let started = log(
        app,
        WipeEntry {
            record: WipeRecord {
                at: now(),
                scope,
                accounts: 0,
                dav: 0,
                failed: 0,
            },
            id: Some(order.id.clone()),
            refused: false,
            complete: None,
        },
    );
    if !started {
        return Outcome::Nothing;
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
    // Ergebnis ersetzt den Eintrag „begonnen“ (Protokoll liegt außerhalb
    // des Tresors und überdauert auch einen Tresor-Reset).
    let mut complete = failed == 0;
    let mut vault_deleted = false;
    if scope == WipeScope::All {
        // Token entfernen (weitere Abfragen und Tunnel enden), dann den
        // Tresor löschen wie bei „Master-Passwort vergessen“.
        let token_removed = crate::relay::forget_token(app, &state.trust).is_ok();
        // Festlegung (#142) aufheben: Das Gerät beginnt neu.
        crate::relay::reset(app);
        let st = Arc::clone(state);
        vault_deleted = tauri::async_runtime::spawn_blocking(move || {
            st.lock_all();
            st.reset_vault()
        })
        .await
        .is_ok_and(|r| r.is_ok());
        complete = complete && token_removed && vault_deleted;
        crate::notify::forget(app);
    } else {
        crate::notify::refresh(app);
    }
    let logged = log(
        app,
        WipeEntry {
            record: WipeRecord {
                at: now(),
                scope,
                accounts,
                dav,
                failed,
            },
            id: Some(order.id),
            refused: false,
            complete: Some(complete),
        },
    );
    let complete = complete && logged;
    let _ = app.emit(
        EVENT,
        WipeEvent {
            scope,
            accounts,
            dav,
            failed,
            complete,
            vault_deleted,
        },
    );
    Outcome::Done { complete }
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
pub fn relay_wipe_log(app: AppHandle) -> CmdResult<Vec<WipeEntry>> {
    let dir = crate::relay::config_dir(&app)?;
    Ok(autoconfig::wipe_entries(&dir.join(LOG_FILE)))
}

/// Lokale Obergrenze für Remote-Wipe (#184).
#[tauri::command]
pub fn relay_wipe_limit_get(
    state: tauri::State<'_, Arc<AppState>>,
) -> CmdResult<autoconfig::WipeLimit> {
    vault_db(&state)
        .ok_or_else(|| tresor::Error::Locked.to_string())?
        .run(|c| autoconfig::wipe_limit(c))
        .map_err(|e| e.to_string())
}

/// Setzt die Obergrenze; nur mit Master-Passwort (nicht nebenbei an einem
/// unbeaufsichtigten, entsperrten Gerät abschaltbar).
#[tauri::command]
pub async fn relay_wipe_limit_set(
    state: tauri::State<'_, Arc<AppState>>,
    password: String,
    limit: autoconfig::WipeLimit,
) -> CmdResult<autoconfig::WipeLimit> {
    let password = zeroize::Zeroizing::new(password);
    let vault = state
        .vault()
        .ok_or_else(|| tresor::Error::Locked.to_string())?;
    let db = vault_db(&state).ok_or_else(|| tresor::Error::Locked.to_string())?;
    tauri::async_runtime::spawn_blocking(move || vault.verify_password(&password))
        .await
        .map_err(|_| "Interner Fehler.".to_owned())?
        .map_err(|e| e.to_string())?;
    db.run(|c| autoconfig::set_wipe_limit(c, limit))
        .map_err(|e| e.to_string())?;
    Ok(limit)
}
