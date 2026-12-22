//! Tauri-Anbindung: Befehle für die Oberfläche und Überwachung der Sperre.

mod appdirs;
/// Bezeichner aus `tauri.conf.json` (#188); Test prüft die Übereinstimmung.
const APP_IDENTIFIER: &str = "io.github.h2-invent-smc.securemailclient";
mod accounts;
mod attachments;
mod autoconfig;
mod backup;
mod crypto;
mod dav;
mod drafts;
mod html;
mod hwtoken_cmd;
mod invite;
mod keys;
/// Linux-Umgebung für WebKitGTK (#161); öffentlich für `main`.
pub mod linux_env;
mod mail;
mod mailto;
mod notify;
mod outbox;
mod reactions;
mod relay;
mod tray;
mod ui;
mod update;
mod wipe;

use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use mailkern::credentials::{CachedStore, CredentialStore, SessionStore, SystemKeyring};
use mailkern::tls::Trust;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::watch;
use tresor::{AutoLock, KdfParams, Vault, autolock};
use zeroize::Zeroizing;

/// Ereignis an die Oberfläche, wenn der Tresor gesperrt wurde.
pub const EVENT_LOCKED: &str = "tresor-gesperrt";

/// Abfrageintervall für Inaktivität und Systemsperre.
const POLL_INTERVAL: Duration = Duration::from_secs(2);
/// Prüftakt für fällige Kalender- und Kontaktabgleiche.
const DAV_TICK: Duration = Duration::from_secs(20);

pub(crate) struct AppState {
    dir: PathBuf,
    vault: RwLock<Option<Arc<Vault>>>,
    autolock: AutoLock,
    /// Zugangsdaten: Schlüsselbund des Systems oder nur Arbeitsspeicher.
    pub(crate) creds: Arc<dyn CredentialStore>,
    /// Zwischenspeicher vor dem Schlüsselbund (bis zur Sperre).
    pub(crate) creds_cache: Arc<CachedStore>,
    session_creds: Arc<SessionStore>,
    /// Zählt Sperren; laufende Netzwerkaufträge brechen beim Wechsel ab.
    pub(crate) lock_gen: watch::Sender<u64>,
    pub(crate) trust: Trust,
    pub(crate) running: mail::Running,
    pub(crate) pending_keys: keys::Pending,
    pub(crate) found_keys: keys::FoundKeys,
    /// Ablegen von Schlüsseldateien aktiv (Schlüsselverwaltung offen).
    pub(crate) key_drop: std::sync::atomic::AtomicBool,
    /// Vom Relay geladene, noch nicht angewendete Konfiguration.
    pub(crate) autoconfig: autoconfig::Pending,
    /// Konto des offenen Verfassen-Fensters: abgelegte Dateien werden Anhänge.
    pub(crate) compose_drop: std::sync::Mutex<Option<String>>,
    /// Benachrichtigungen (neue Mails, Erinnerungen).
    pub(crate) notify: notify::Notifier,
    /// Abgeschottete HTML-Ansichten (nur Arbeitsspeicher, bis zur Sperre).
    pub(crate) html_views: html::Views,
    /// Ordner für im Standardprogramm geöffnete Anhänge (#153); wird beim
    /// Sperren, Beenden und Start gelöscht.
    pub(crate) open_dir: PathBuf,
}

impl AppState {
    pub(crate) fn vault(&self) -> Option<Arc<Vault>> {
        self.vault.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Sperrt alles: neue Aufträge abweisen, laufende Netzwerkaufträge
    /// abbrechen, Datenbank schließen, Passwörter im Arbeitsspeicher löschen.
    pub(crate) fn lock_all(&self) {
        self.lock_gen.send_modify(|g| *g += 1);
        if let Some(v) = self.vault() {
            v.lock();
        }
        // Erst den Zwischenspeicher sperren (weist neue Ablagen ab), dann
        // den reinen Arbeitsspeicher leeren (#183).
        self.creds_cache.lock();
        self.session_creds.clear();
        self.pending_keys.clear();
        self.found_keys.clear();
        self.html_views.clear();
        self.autoconfig.clear();
        // Klartextkopien geöffneter Anhänge entfernen (#153).
        let _ = mailkern::viewer::clear(&self.open_dir);
    }

    /// Verwirft den (gesperrten) Tresor und löscht seine Dateien.
    pub(crate) fn reset_vault(&self) -> tresor::Result<()> {
        let mut slot = self.vault.write().unwrap_or_else(|e| e.into_inner());
        if let Some(v) = slot.take() {
            v.lock();
        }
        Vault::reset(&self.dir)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Status {
    initialized: bool,
    unlocked: bool,
    auto_lock_minutes: u32,
}

/// Version und Build-Kennung für den Fuß der Einstellungen.
#[derive(Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct AppInfo {
    /// Version aus der Tauri-Konfiguration; Releases: `0.0.<Laufnummer>`.
    version: String,
    /// GitHub-Actions-Lauf (`run_id`) des Release-Builds, sonst `None`.
    run_id: Option<String>,
    /// Commit des Release-Builds (gekürzt), sonst `None`.
    commit: Option<String>,
}

/// Nur Ziffern bzw. Hex-Zeichen übernehmen (Werte stammen aus der
/// Build-Umgebung, werden aber nur geprüft angezeigt).
fn build_info(version: &str, run_id: Option<&str>, commit: Option<&str>) -> AppInfo {
    let run_id = run_id
        .filter(|r| !r.is_empty() && r.len() <= 20 && r.bytes().all(|b| b.is_ascii_digit()))
        .map(str::to_owned);
    let commit = commit
        .filter(|c| c.len() >= 7 && c.len() <= 64 && c.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(|c| c[..12.min(c.len())].to_ascii_lowercase());
    AppInfo {
        version: version.to_owned(),
        run_id,
        commit,
    }
}

#[tauri::command]
fn app_info(app: tauri::AppHandle) -> AppInfo {
    build_info(
        &app.package_info().version.to_string(),
        option_env!("SMC_BUILD_RUN_ID"),
        option_env!("SMC_BUILD_COMMIT"),
    )
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum LockReason {
    Manual,
    Inactivity,
    SystemLock,
    Sleep,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LockedEvent {
    pub(crate) reason: LockReason,
}

pub(crate) type CmdResult<T> = Result<T, String>;

/// Führt einen Netzwerkauftrag aus und bricht ihn bei einer Sperre ab.
pub(crate) async fn cancellable<T>(
    state: &AppState,
    fut: impl Future<Output = mailkern::Result<T>>,
) -> CmdResult<T> {
    until_locked(&state.lock_gen, fut)
        .await
        .map_err(|e| e.to_string())
}

/// Kern von [`cancellable`] (#178): Die Sperrgeneration wird beim Aufruf
/// festgehalten; eine Sperre gewinnt auch, wenn sie gleichzeitig mit dem
/// Ergebnis bereitsteht (`biased`), und nach dem Ergebnis wird erneut
/// geprüft. Ein Ergebnis aus einer Zeit mit Sperre wird nie zurückgegeben.
async fn until_locked<T>(
    lock_gen: &watch::Sender<u64>,
    fut: impl Future<Output = mailkern::Result<T>>,
) -> mailkern::Result<T> {
    let mut rx = lock_gen.subscribe();
    let start = *rx.borrow_and_update();
    let r = tokio::select! {
        biased;
        _ = rx.changed() => return Err(mailkern::Error::Cancelled),
        r = fut => r,
    };
    if *lock_gen.borrow() != start {
        return Err(mailkern::Error::Cancelled);
    }
    r
}

fn msg(e: tresor::Error) -> String {
    e.to_string()
}

/// Führt rechenintensive Arbeit (Argon2) außerhalb des UI-Threads aus.
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> CmdResult<T> + Send + 'static,
) -> CmdResult<T> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|_| "Interner Fehler.".to_owned())?
}

#[tauri::command]
fn status(state: State<'_, Arc<AppState>>) -> Status {
    let vault = state.vault();
    let unlocked = vault.as_ref().is_some_and(|v| v.is_unlocked());
    Status {
        initialized: vault.is_some(),
        unlocked,
        auto_lock_minutes: state.autolock.minutes(),
    }
}

#[tauri::command]
async fn setup(
    state: State<'_, Arc<AppState>>,
    password: String,
    confirm: String,
) -> CmdResult<()> {
    let password = Zeroizing::new(password);
    let confirm = Zeroizing::new(confirm);
    if *password != *confirm {
        return Err("Die Passwörter stimmen nicht überein.".to_owned());
    }
    if state.vault().is_some() {
        return Err(msg(tresor::Error::AlreadyExists));
    }
    let st = Arc::clone(&state);
    blocking(move || {
        let vault = Vault::create(&st.dir, &password, KdfParams::RECOMMENDED).map_err(msg)?;
        let minutes = vault.auto_lock_minutes().map_err(msg)?;
        st.autolock.set_minutes(minutes);
        st.autolock.touch(Instant::now());
        *st.vault.write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(vault));
        st.creds_cache.unlock();
        Ok(())
    })
    .await
}

#[tauri::command]
async fn unlock(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    password: String,
) -> CmdResult<()> {
    let password = Zeroizing::new(password);
    let vault = state.vault().ok_or_else(|| msg(tresor::Error::NotFound))?;
    let st = Arc::clone(&state);
    let session = blocking(move || {
        let session = vault.unlock_session(&password).map_err(msg)?;
        activate_session(&st, &vault, session)?;
        Ok(session)
    })
    .await?;
    after_unlock(app, &state, session);
    Ok(())
}

/// Aktiviert Zugangsdaten-Cache und Inaktivitätssperre für die gerade
/// entsperrte Sitzung (#175). Wurde inzwischen gesperrt, bleibt alles
/// gesperrt: der Cache wird wieder geschlossen und die Entsperrung gilt als
/// abgebrochen.
pub(crate) fn activate_session(state: &AppState, vault: &Vault, session: u64) -> CmdResult<()> {
    state.creds_cache.unlock();
    let minutes = vault.auto_lock_minutes().map_err(msg)?;
    state.autolock.set_minutes(minutes);
    state.autolock.touch(Instant::now());
    if !vault.is_current_session(session) {
        state.creds_cache.lock();
        return Err(msg(tresor::Error::UnlockCancelled));
    }
    Ok(())
}

/// Ist `session` die aktuell entsperrte Sitzung?
pub(crate) fn session_current(state: &AppState, session: u64) -> bool {
    state.vault().is_some_and(|v| v.is_current_session(session))
}

/// Nach jedem Entsperren (Passwort oder Hardware-Token), nur für die
/// Sitzung `session` (#175): nach einer Sperre startet nichts mehr.
pub(crate) fn after_unlock(app: AppHandle, state: &Arc<AppState>, session: u64) {
    if !session_current(state, session) {
        return;
    }
    // Unterbrochene Sendevorgänge sind unklar; dann Änderungen abgleichen
    // (Konzept Kap. 2).
    outbox::recover(state);
    drafts::purge_orphans(state);
    let st = Arc::clone(state);
    tauri::async_runtime::spawn(async move {
        // Remote-Wipe zuerst: nichts abgleichen, was gelöscht werden soll.
        wipe::check(&app, &st).await;
        if !session_current(&st, session) {
            return;
        }
        notify::refresh(&app);
        mail::sync_all(&app, &st).await;
        dav::sync_all(&app, &st).await;
        notify::refresh(&app);
    });
}

#[tauri::command]
async fn lock(app: AppHandle, state: State<'_, Arc<AppState>>) -> CmdResult<()> {
    // Wartet ggf. auf eine laufende Operation, daher nicht im UI-Thread.
    let st = Arc::clone(&state);
    blocking(move || {
        st.lock_all();
        Ok(())
    })
    .await?;
    let _ = app.emit(
        EVENT_LOCKED,
        LockedEvent {
            reason: LockReason::Manual,
        },
    );
    Ok(())
}

#[tauri::command]
fn report_activity(state: State<'_, Arc<AppState>>) {
    state.autolock.touch(Instant::now());
}

#[tauri::command]
fn set_auto_lock_minutes(state: State<'_, Arc<AppState>>, minutes: u32) -> CmdResult<()> {
    let vault = state.vault().ok_or_else(|| msg(tresor::Error::Locked))?;
    vault.set_auto_lock_minutes(minutes).map_err(msg)?;
    state.autolock.set_minutes(minutes);
    state.autolock.touch(Instant::now());
    Ok(())
}

#[tauri::command]
async fn change_password(
    state: State<'_, Arc<AppState>>,
    old: String,
    new: String,
    confirm: String,
) -> CmdResult<()> {
    let (old, new, confirm) = (
        Zeroizing::new(old),
        Zeroizing::new(new),
        Zeroizing::new(confirm),
    );
    if *new != *confirm {
        return Err("Die neuen Passwörter stimmen nicht überein.".to_owned());
    }
    let vault = state.vault().ok_or_else(|| msg(tresor::Error::Locked))?;
    blocking(move || vault.change_password(&old, &new).map_err(msg)).await
}

/// Erneuert den Datenschlüssel (#176): neue Verschlüsselung der Datenbank,
/// alle Hardware-Token werden entfernt. Nur entsperrt, mit Master-Passwort.
#[tauri::command]
async fn vault_rotate_key(state: State<'_, Arc<AppState>>, password: String) -> CmdResult<()> {
    let password = Zeroizing::new(password);
    let vault = state.vault().ok_or_else(|| msg(tresor::Error::Locked))?;
    blocking(move || vault.rotate_key(&password, None).map_err(msg)).await
}

/// Lücke zwischen zwei Abfragen, ab der ein Ruhezustand angenommen wird.
const SLEEP_GAP: Duration = Duration::from_secs(30);

/// Hat zwischen zwei Abfragen ein Ruhezustand stattgefunden?
///
/// Je nach System läuft die monotone Uhr im Ruhezustand weiter (Windows) oder
/// steht still (Linux, macOS); die Systemuhr läuft immer weiter. Deshalb zählt
/// die größere der beiden Spannen. Ein Sprung der Systemuhr nach vorn führt
/// im Zweifel zu einer Sperre, das ist der sichere Fehlerzustand.
fn slept(mono_elapsed: Duration, wall_elapsed: Option<Duration>) -> bool {
    mono_elapsed.max(wall_elapsed.unwrap_or_default()) >= SLEEP_GAP
}

/// Entscheidet, ob und warum gesperrt wird. Reihenfolge: Ruhezustand,
/// Systemsperre, Inaktivität.
fn lock_reason(slept: bool, system_lock_started: bool, inactive: bool) -> Option<LockReason> {
    if slept {
        Some(LockReason::Sleep)
    } else if system_lock_started {
        Some(LockReason::SystemLock)
    } else if inactive {
        Some(LockReason::Inactivity)
    } else {
        None
    }
}

/// Entscheidung des Sperr-Wächters (#175): entsperrt wie [`lock_reason`];
/// während einer laufenden Entsperrung nur Ruhezustand und Systemsperre
/// (Inaktivität zählt dort nicht); sonst nichts.
fn watch_decision(
    unlocked: bool,
    unlock_pending: bool,
    slept: bool,
    system_lock_started: bool,
    inactive: bool,
) -> Option<LockReason> {
    if unlocked {
        lock_reason(slept, system_lock_started, inactive)
    } else if unlock_pending {
        lock_reason(slept, system_lock_started, false)
    } else {
        None
    }
}

/// Hintergrund-Thread: sperrt bei Ruhezustand, Systemsperre und Inaktivität.
fn spawn_lock_watcher(app: AppHandle, state: Arc<AppState>) {
    thread::Builder::new()
        .name("sperr-waechter".into())
        .spawn(move || {
            let mut monitor = systemsperre::Monitor::new();
            let mut was_locked = None;
            let mut last_mono = Instant::now();
            let mut last_wall = SystemTime::now();
            loop {
                thread::sleep(POLL_INTERVAL);

                let (now_mono, now_wall) = (Instant::now(), SystemTime::now());
                let after_sleep = slept(
                    now_mono.saturating_duration_since(last_mono),
                    now_wall.duration_since(last_wall).ok(),
                );
                (last_mono, last_wall) = (now_mono, now_wall);

                // Auf den Wechsel zu „gesperrt“ reagieren, nicht auf den
                // Dauerzustand: Meldet ein System fälschlich dauerhaft
                // „gesperrt“, entsteht so keine Sperrschleife.
                let system_locked = monitor.is_locked();
                let system_lock_started = system_locked == Some(true) && was_locked != Some(true);
                was_locked = system_locked;

                let Some(vault) = state.vault() else { continue };
                let unlocked = vault.is_unlocked();
                // #175: Auch während einer laufenden Entsperrung zählen
                // Ruhezustand und Systemsperre (die Sperre verwirft sie).
                let pending = vault.unlock_pending();
                let inactive = unlocked && state.autolock.expired(Instant::now());
                if let Some(reason) = watch_decision(
                    unlocked,
                    pending,
                    after_sleep,
                    system_lock_started,
                    inactive,
                ) {
                    state.lock_all();
                    let _ = app.emit(EVENT_LOCKED, LockedEvent { reason });
                }
            }
        })
        .expect("Sperr-Wächter konnte nicht gestartet werden");
}

/// Kalender und Kontakte: Takt je Konto (1–60 Minuten), Prüfung alle 20 s,
/// nur im entsperrten Zustand. Zählt nicht als Aktivität für die Sperre.
fn spawn_dav_timer(app: AppHandle, state: Arc<AppState>) {
    tauri::async_runtime::spawn(async move {
        let mut tick = tokio::time::interval(DAV_TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut attempts = std::collections::HashMap::new();
        loop {
            tick.tick().await;
            if state.vault().is_some_and(|v| v.is_unlocked()) {
                dav::sync_due(&app, &state, &mut attempts).await;
            } else {
                attempts.clear();
            }
        }
    });
}

/// Automatischer Mail-Abgleich je Konto nach eigenem Takt (1–60 Minuten),
/// nur im entsperrten Zustand. Zählt nicht als Aktivität für die Sperre.
fn spawn_sync_timer(app: AppHandle, state: Arc<AppState>) {
    tauri::async_runtime::spawn(async move {
        let mut tick = tokio::time::interval(DAV_TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut attempts = std::collections::HashMap::new();
        loop {
            tick.tick().await;
            if state.vault().is_some_and(|v| v.is_unlocked()) {
                mail::sync_due(&app, &state, &mut attempts).await;
            } else {
                attempts.clear();
            }
        }
    });
}

/// Ist ein Abgleich fällig? Maßgeblich ist der letzte Abgleich oder
/// Versuch; offene lokale Änderungen werden spätestens nach 60 s erneut
/// gesendet. Gilt für Mail sowie Kalender und Kontakte.
pub(crate) fn is_due(
    now: i64,
    last_sync: Option<i64>,
    last_attempt: Option<i64>,
    minutes: u32,
    pending: bool,
) -> bool {
    let last = last_sync.unwrap_or(0).max(last_attempt.unwrap_or(0));
    let elapsed = now - last;
    elapsed >= i64::from(minutes) * 60 || (pending && elapsed >= 60)
}

/// Tresorordner. Unter macOS mit Endung `.noindex`, die Spotlight nie
/// indiziert; ein älterer Ordner `tresor` wird einmalig umbenannt.
fn vault_dir(data: &std::path::Path) -> PathBuf {
    let plain = data.join("tresor");
    if cfg!(target_os = "macos") {
        let hidden = data.join("tresor.noindex");
        if !hidden.exists() && plain.is_dir() && std::fs::rename(&plain, &hidden).is_err() {
            return plain;
        }
        hidden
    } else {
        plain
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // #188: App-Ordner des alten Bezeichners übernehmen, bevor Tauri oder ein
    // Plugin einen neuen Ordner anlegt.
    appdirs::migrate(APP_IDENTIFIER);
    tauri::Builder::default()
        // Zuerst: nur eine Instanz. Ein zweiter Start (z. B. über einen
        // mailto-Link) gibt Link und Fokus an die laufende App weiter.
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            mailto::show_main(app);
        }))
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        // Nur für den Kern (Links aus der HTML-Ansicht); die Oberfläche hat
        // keine opener-Rechte in den Capabilities.
        .plugin(tauri_plugin_opener::init())
        .register_asynchronous_uri_scheme_protocol(html::SCHEME, |ctx, request, responder| {
            let app = ctx.app_handle().clone();
            tauri::async_runtime::spawn(async move {
                let resp = match app.try_state::<Arc<AppState>>() {
                    Some(state) => html::respond(&state, &request),
                    None => tauri::http::Response::builder()
                        .status(404)
                        .body(Vec::new())
                        .unwrap_or_default(),
                };
                responder.respond(resp);
            });
        })
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec![tray::HIDDEN_ARG]),
        ))
        .setup(|app| {
            // Zuerst: geladenes Update installieren (startet dann neu).
            update::at_start(app.handle());
            let data_dir = appdirs::data(app.handle())?;
            let dir = vault_dir(&data_dir);
            // Reste geöffneter Anhänge (z. B. nach einem Absturz) entfernen.
            let open_dir = attachments::open_dir(&data_dir);
            let _ = mailkern::viewer::clear(&open_dir);
            let vault = if Vault::exists(&dir) {
                Some(Arc::new(Vault::open(&dir)?))
            } else {
                None
            };
            let session_creds = Arc::new(SessionStore::default());
            let base: Arc<dyn CredentialStore> = if SystemKeyring::available() {
                Arc::new(SystemKeyring)
            } else {
                session_creds.clone()
            };
            let creds_cache = Arc::new(CachedStore::new(base));
            let creds: Arc<dyn CredentialStore> = creds_cache.clone();
            // Relay vor jeder Verbindung setzen (gilt auch gesperrt).
            relay::init(app.handle(), &Trust::Platform);
            let state = Arc::new(AppState {
                dir,
                vault: RwLock::new(vault),
                autolock: AutoLock::new(autolock::DEFAULT_MINUTES, Instant::now()),
                creds,
                creds_cache,
                session_creds,
                lock_gen: watch::channel(0).0,
                trust: Trust::Platform,
                running: Default::default(),
                pending_keys: Default::default(),
                found_keys: Default::default(),
                key_drop: Default::default(),
                autoconfig: Default::default(),
                compose_drop: Default::default(),
                notify: Default::default(),
                html_views: Default::default(),
                open_dir,
            });
            // Erscheinungsbild der Titelleiste schon vor dem Entsperren setzen.
            if let Ok(cfg) = appdirs::config(app.handle()) {
                ui::apply_window_theme(app.handle(), ui::load(&cfg).theme);
            }
            spawn_lock_watcher(app.handle().clone(), Arc::clone(&state));
            spawn_sync_timer(app.handle().clone(), Arc::clone(&state));
            spawn_dav_timer(app.handle().clone(), Arc::clone(&state));
            relay::spawn_monitor(app.handle().clone());
            wipe::spawn_timer(app.handle().clone(), Arc::clone(&state));
            // Nach relay::init: Update-Suche läuft über einen eingestellten Relay.
            update::spawn_check(app.handle());
            app.manage(state);
            // mailto-Links (beim Start übergeben oder später).
            mailto::init(app.handle());
            notify::init(app.handle());
            tray::init(app.handle());
            // Autostart: ausgeblendet starten (nur mit Tray, sonst sichtbar).
            if tray::active()
                && std::env::args().any(|a| a == tray::HIDDEN_ARG)
                && let Some(w) = app.get_webview_window("main")
            {
                let _ = w.hide();
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            // Mit Tray: Schließen blendet nur aus, die App läuft weiter.
            if let tauri::WindowEvent::CloseRequested { api, .. } = event
                && tray::active()
            {
                api.prevent_close();
                let _ = window.hide();
            }
            if let tauri::WindowEvent::DragDrop(tauri::DragDropEvent::Drop { paths, .. }) = event {
                let app = window.app_handle();
                if let Some(state) = app.try_state::<Arc<AppState>>()
                    && !drafts::attach_dropped(app, &state, paths)
                {
                    keys::import_dropped(app, &state, paths);
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            status,
            app_info,
            setup,
            unlock,
            hwtoken_cmd::hwtoken_status,
            hwtoken_cmd::hwtoken_add,
            hwtoken_cmd::hwtoken_remove,
            hwtoken_cmd::unlock_hwtoken,
            lock,
            report_activity,
            set_auto_lock_minutes,
            change_password,
            vault_rotate_key,
            backup::backup_status,
            backup::backup_new_secret,
            backup::backup_create,
            backup::backup_restore,
            backup::vault_reset,
            html::html_view,
            relay::relay_get,
            relay::relay_set,
            relay::relay_forget_token,
            relay::relay_status,
            relay::relay_probe,
            autoconfig::relay_config_fetch,
            autoconfig::relay_config_apply,
            wipe::relay_wipe_log,
            autoconfig::relay_managed,
            autoconfig::app_restart,
            html::open_link,
            accounts::list_accounts,
            accounts::add_account,
            accounts::delete_account,
            accounts::reorder_account,
            accounts::aliases_list,
            accounts::alias_save,
            accounts::alias_delete,
            accounts::senders_list,
            accounts::test_account,
            mail::sync_account,
            mail::list_folders,
            mail::list_unified_inbox,
            mail::mark_folder_read,
            mail::sync_folder,
            mail::favorites_get,
            mail::favorites_set,
            mail::account_colors_get,
            mail::account_color_set,
            mail::list_messages,
            mail::message_threads,
            mail::read_message,
            outbox::send_message,
            outbox::list_outbox,
            outbox::resend_outbox,
            outbox::discard_outbox,
            outbox::reply_info,
            reactions::message_reactions,
            reactions::react_to_message,
            outbox::check_recipients,
            ui::ui_preferences_get,
            mailto::mailto_take,
            mailto::mailto_status,
            mailto::mailto_register_default,
            update::update_status,
            update::update_set_enabled,
            update::update_restart,
            update::update_open_package,
            ui::ui_preferences_set,
            ui::ui_selection_get,
            ui::ui_selection_set,
            ui::html_default_get,
            ui::html_default_set,
            ui::calendar_view_get,
            ui::calendar_view_set,
            ui::flag_color_get,
            ui::flag_color_set,
            ui::work_hours_get,
            ui::work_hours_set,
            ui::read_after_get,
            ui::read_after_set,
            ui::conversation_view_get,
            ui::conversation_view_set,
            ui::conversation_expand_get,
            ui::conversation_expand_set,
            accounts::update_account,
            accounts::account_deletion_summary,
            keys::lookup_keys,
            keys::import_found_key,
            keys::publish_key,
            keys::set_key_drop,
            drafts::set_compose_drop,
            mail::delete_messages,
            mail::search_messages,
            mail::server_search,
            dav::dav_list_accounts,
            dav::dav_add_account,
            dav::dav_delete_account,
            dav::dav_sync,
            dav::dav_list_collections,
            dav::dav_set_collection_enabled,
            dav::dav_open_link,
            html::dav_event_html,
            dav::dav_set_collection_color,
            dav::dav_events,
            dav::dav_contacts,
            dav::dav_item,
            dav::dav_save_event,
            dav::dav_save_contact,
            dav::dav_contact_key_import,
            dav::dav_delete_item,
            dav::dav_delete_occurrence,
            dav::dav_resolve_conflict,
            dav::dav_set_sync_interval,
            dav::dav_discard_pending,
            dav::dav_local_get,
            dav::dav_local_set,
            dav::dav_contacts_with_email,
            invite::ics_preview,
            invite::ics_import,
            invite::invite_respond,
            invite::invite_calendar_get,
            invite::invite_calendar_set,
            crypto::crypto_preferences_get,
            crypto::crypto_preferences_set,
            outbox::forward_info,
            drafts::pick_attachments,
            drafts::remove_attachment,
            dav::suggest_addresses,
            dav::dav_subscribe,
            tray::autostart_get,
            tray::autostart_set,
            tray::tray_available,
            mail::move_messages,
            mail::create_folder,
            mail::rename_folder,
            mail::folder_delete_check,
            mail::delete_folder,
            mail::rules_list,
            mail::rules_save,
            mail::rules_delete,
            mail::rules_reorder,
            mail::rules_log,
            mail::rules_run,
            mail::labels_list,
            mail::label_create,
            mail::label_rename,
            mail::label_delete,
            mail::label_set_color,
            mail::set_message_label,
            mail::archive_messages,
            mail::set_message_flag,
            accounts::account_signature_get,
            accounts::account_signature_set,
            accounts::account_protect_subject_get,
            accounts::account_protect_subject_set,
            accounts::account_sync_since_get,
            accounts::account_sync_since_set,
            notify::notify_preferences_get,
            mail::mark_read,
            mail::mail_sync_info,
            mail::set_mail_sync_interval,
            mail::sync_soon_cmd,
            accounts::account_password,
            accounts::forget_account_password,
            notify::notify_preferences_set,
            drafts::list_drafts,
            drafts::open_draft,
            drafts::save_draft,
            drafts::delete_draft,
            drafts::edit_server_draft,
            drafts::save_server_draft,
            attachments::export_attachment,
            attachments::open_attachment,
            keys::list_keys,
            keys::import_keys_text,
            keys::import_keys_file,
            keys::import_keys_pending,
            keys::cancel_key_import,
            keys::delete_key,
            keys::generate_key,
            keys::export_key,
            keys::autocrypt_get,
            keys::autocrypt_set,
            keys::autocrypt_import
        ])
        .build(tauri::generate_context!())
        .expect("Fehler beim Starten der Anwendung")
        .run(|app, event| {
            // Beim Beenden: Klartextkopien geöffneter Anhänge entfernen (#153).
            if let tauri::RunEvent::Exit = event
                && let Some(state) = app.try_state::<Arc<AppState>>()
            {
                let _ = mailkern::viewer::clear(&state.open_dir);
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_kennung_nur_geprueft() {
        let i = build_info("0.0.42", Some("47340462151"), Some("B530C83ABCDEF0123"));
        assert_eq!(i.version, "0.0.42");
        assert_eq!(i.run_id.as_deref(), Some("47340462151"));
        assert_eq!(i.commit.as_deref(), Some("b530c83abcde"));
        // Entwicklungsbuild ohne Angaben.
        assert_eq!(build_info("0.0.0", None, None).run_id, None);
        // Unerwartete Werte werden nicht angezeigt.
        let i = build_info("0.0.1", Some("12<script>"), Some("xyz"));
        assert_eq!((i.run_id, i.commit), (None, None));
        assert_eq!(build_info("0.0.1", Some(""), Some("abc")).run_id, None);
    }

    #[test]
    fn ruhezustand_wird_erkannt() {
        let poll = POLL_INTERVAL;
        // Normaler Takt: kein Ruhezustand.
        assert!(!slept(poll, Some(poll)));
        // Linux/macOS: monotone Uhr steht, Systemuhr springt.
        assert!(slept(poll, Some(Duration::from_secs(3600))));
        // Windows: monotone Uhr läuft weiter.
        assert!(slept(
            Duration::from_secs(3600),
            Some(Duration::from_secs(3600))
        ));
        // Systemuhr zurückgestellt: kein Fehlalarm, kein Absturz.
        assert!(!slept(poll, None));
    }

    #[test]
    fn sperrgrund_reihenfolge() {
        assert!(lock_reason(false, false, false).is_none());
        assert!(matches!(
            lock_reason(true, true, true),
            Some(LockReason::Sleep)
        ));
        assert!(matches!(
            lock_reason(false, true, true),
            Some(LockReason::SystemLock)
        ));
        assert!(matches!(
            lock_reason(false, false, true),
            Some(LockReason::Inactivity)
        ));
    }

    /// #175: Ruhezustand und Systemsperre während einer laufenden
    /// Entsperrung werden nicht verworfen, sondern führen zur Sperre.
    #[test]
    fn waechter_sperrt_auch_waehrend_entsperrung() {
        assert!(matches!(
            watch_decision(false, true, true, false, false),
            Some(LockReason::Sleep)
        ));
        assert!(matches!(
            watch_decision(false, true, false, true, false),
            Some(LockReason::SystemLock)
        ));
        // Inaktivität zählt nur entsperrt.
        assert!(watch_decision(false, true, false, false, true).is_none());
        // Gesperrt und keine Entsperrung: nichts zu tun.
        assert!(watch_decision(false, false, true, true, true).is_none());
        // Entsperrt wie bisher.
        assert!(matches!(
            watch_decision(true, false, false, false, true),
            Some(LockReason::Inactivity)
        ));
    }

    /// #178: Ein Ergebnis, das gleichzeitig mit einer Sperre fertig wird,
    /// oder eine Sperre während des Auftrags führt immer zum Abbruch.
    #[test]
    fn abbrechbar_sperre_gewinnt() {
        tauri::async_runtime::block_on(async {
            let lock_gen = watch::channel(0u64).0;
            // Normalfall.
            assert_eq!(until_locked(&lock_gen, async { Ok(5) }).await.unwrap(), 5);
            // Sperre im selben Schritt wie das Ergebnis.
            let r = until_locked(&lock_gen, async {
                lock_gen.send_modify(|g| *g += 1);
                Ok("klartext")
            })
            .await;
            assert!(matches!(r, Err(mailkern::Error::Cancelled)));
            // Sperre, während der Auftrag wartet.
            let r = until_locked(&lock_gen, async {
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
                lock_gen.send_modify(|g| *g += 1);
                std::future::pending::<()>().await;
                Ok(1)
            })
            .await;
            assert!(matches!(r, Err(mailkern::Error::Cancelled)));
            // Fehler des Auftrags bleibt erhalten, wenn nicht gesperrt.
            let r: mailkern::Result<()> =
                until_locked(&lock_gen, async { Err(mailkern::Error::NotFound) }).await;
            assert!(matches!(r, Err(mailkern::Error::NotFound)));
        });
    }
}
