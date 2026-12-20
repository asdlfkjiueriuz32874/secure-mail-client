//! Systembenachrichtigungen: neue E-Mails und Terminerinnerungen.
//!
//! Entsperrt: neue Mail mit Absender und Betreff, Erinnerung mit Titel.
//! Gesperrt (Entscheidung des Inhabers, AGENTS.md Abschnitt 8): nur
//! „Neue E-Mail im Konto …“ und „Termin im Kalender … findet in x Minuten
//! statt“. Dafür liegen außerhalb des Tresors, in `sperr-hinweise.json` im
//! Konfigurationsordner der App (nur vom Kern geschrieben):
//! - Kontoname, IMAP-Server, Benutzername und Name des Posteingangs,
//! - Zeitpunkte der Erinnerungen der nächsten 7 Tage mit Kalendername.
//!
//! Keine Titel, Absender, Betreffe oder Inhalte. Das Passwort kommt aus dem
//! Schlüsselbund; ohne Schlüsselbund gibt es gesperrt keine Mail-Meldung.
//! Gesperrt öffnet die Überwachung den Posteingang nur lesend und lädt
//! nichts.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mailkern::account::{Security, Server};
use mailkern::credentials::CredentialKey;
use mailkern::dav::ical;
use mailkern::dav::store as dstore;
use mailkern::store::{self, Db, VaultDb};
use mailkern::watch::{self, Target};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, State};
use tokio::sync::{mpsc, watch as twatch};

use crate::{AppState, CmdResult};

const PREFS_FILE: &str = "benachrichtigungen.json";
const HINTS_FILE: &str = "sperr-hinweise.json";
const MAX_FILE: u64 = 256 * 1024;
/// Vorlauf für Erinnerungen außerhalb des Tresors.
const HORIZON: i64 = 7 * 86_400;
/// Erinnerungen, die so lange überfällig sind, werden nicht mehr gezeigt
/// (z. B. nach Ruhezustand).
const LATE: i64 = 10 * 60;
const TICK: Duration = Duration::from_secs(15);
/// Gesperrt höchstens eine Mail-Meldung je Konto in diesem Abstand.
const LOCKED_MAIL_GAP: i64 = 60;

// ---------------------------------------------------------------------------
// Einstellungen

/// Standard-Erinnerung in Minuten.
pub const DEFAULT_ALARMS: [u32; 2] = [15, 60];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NotifyPrefs {
    /// Neue E-Mails (entsperrt: Absender und Betreff).
    pub mail: bool,
    /// Neue E-Mails im gesperrten Zustand („Neue E-Mail im Konto …“).
    pub mail_locked: bool,
    /// Terminerinnerungen.
    pub reminders: bool,
    /// Terminerinnerungen im gesperrten Zustand (ohne Titel).
    pub reminders_locked: bool,
    /// Erinnerung für Termine ohne eigene: keine, 15 oder 60 Minuten vorher.
    pub default_alarm: Option<u32>,
}

impl Default for NotifyPrefs {
    fn default() -> Self {
        NotifyPrefs {
            mail: true,
            mail_locked: true,
            reminders: true,
            reminders_locked: true,
            default_alarm: None,
        }
    }
}

impl NotifyPrefs {
    fn sanitized(mut self) -> Self {
        if self
            .default_alarm
            .is_some_and(|m| !DEFAULT_ALARMS.contains(&m))
        {
            self.default_alarm = None;
        }
        self
    }
}

/// Liest eine kleine JSON-Datei; fehlt sie oder ist sie ungültig: Standard.
fn read_json<T: for<'de> Deserialize<'de> + Default>(path: &Path) -> T {
    std::fs::metadata(path)
        .ok()
        .filter(|m| m.len() <= MAX_FILE)
        .and_then(|_| std::fs::read(path).ok())
        .and_then(|d| serde_json::from_slice(&d).ok())
        .unwrap_or_default()
}

/// Schreibt atomar (temporäre Datei, dann Umbenennen).
fn write_json<T: Serialize>(dir: &Path, name: &str, v: &T) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!("{name}.tmp"));
    std::fs::write(
        &tmp,
        serde_json::to_vec_pretty(v).map_err(std::io::Error::other)?,
    )?;
    std::fs::rename(&tmp, dir.join(name))
}

pub fn load_prefs(dir: &Path) -> NotifyPrefs {
    read_json::<NotifyPrefs>(&dir.join(PREFS_FILE)).sanitized()
}

// ---------------------------------------------------------------------------
// Hinweise für den gesperrten Zustand

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hints {
    pub accounts: Vec<HintAccount>,
    pub reminders: Vec<HintReminder>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HintAccount {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    /// `tls` oder `starttls`.
    pub security: String,
    pub username: String,
    pub inbox: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HintReminder {
    pub at: i64,
    pub start: i64,
    pub calendar: String,
}

impl HintAccount {
    fn target(&self) -> Option<Target> {
        let security = match self.security.as_str() {
            "tls" => Security::Tls,
            "starttls" => Security::StartTls,
            _ => return None,
        };
        // Werte aus einer Datei außerhalb des Tresors: wie Nutzereingaben prüfen.
        if self.host.is_empty()
            || self.host.len() > 253
            || self.username.len() > 254
            || self.inbox.is_empty()
            || self.inbox.len() > 200
            || [&self.host, &self.username, &self.inbox, &self.name]
                .iter()
                .any(|s| s.chars().any(char::is_control))
        {
            return None;
        }
        Some(Target {
            account_id: self.id.clone(),
            name: self.name.chars().take(100).collect(),
            imap: Server {
                host: self.host.clone(),
                port: self.port,
                security,
            },
            username: self.username.clone(),
            inbox: self.inbox.clone(),
        })
    }

    fn from_target(t: &Target) -> HintAccount {
        HintAccount {
            id: t.account_id.clone(),
            name: t.name.clone(),
            host: t.imap.host.clone(),
            port: t.imap.port,
            security: match t.imap.security {
                Security::Tls => "tls",
                Security::StartTls => "starttls",
            }
            .into(),
            username: t.username.clone(),
            inbox: t.inbox.clone(),
        }
    }
}

// ---------------------------------------------------------------------------
// Texte

/// Text einer Erinnerung. Ohne Titel (gesperrt) nur Kalender und Abstand.
pub fn reminder_text(
    title: Option<&str>,
    calendar: &str,
    start: i64,
    now: i64,
) -> (String, String) {
    let mins = (start - now + 59).div_euclid(60);
    let when = if mins <= 0 {
        "jetzt".to_owned()
    } else if mins == 1 {
        "in 1 Minute".to_owned()
    } else if mins < 120 {
        format!("in {mins} Minuten")
    } else {
        format!("in {} Stunden", mins / 60)
    };
    match title {
        Some(t) => {
            let t = if t.trim().is_empty() {
                "(ohne Titel)"
            } else {
                t.trim()
            };
            (
                format!("Termin: {}", short(t, 80)),
                format!("Kalender {} – beginnt {when}", short(calendar, 60)),
            )
        }
        None => (
            "Termin".into(),
            if mins <= 0 {
                format!("Termin im Kalender {} beginnt jetzt", short(calendar, 60))
            } else {
                format!(
                    "Termin im Kalender {} findet {when} statt",
                    short(calendar, 60)
                )
            },
        ),
    }
}

/// Text für neue E-Mails (entsperrt). `list`: Absender und Betreff.
pub fn mail_text(account: &str, total: i64, list: &[(String, String)]) -> (String, String) {
    let sender = |f: &str| short(&mailkern_sender(f), 60);
    if total <= 1
        && let Some((from, subject)) = list.first()
    {
        return (
            format!("Neue E-Mail – {}", short(account, 60)),
            format!("{}: {}", sender(from), short(subject, 120)),
        );
    }
    let body = list
        .iter()
        .take(3)
        .map(|(f, s)| format!("{}: {}", sender(f), short(s, 60)))
        .collect::<Vec<_>>()
        .join("\n");
    (
        format!("{total} neue E-Mails – {}", short(account, 60)),
        body,
    )
}

/// Text für neue E-Mails im gesperrten Zustand.
pub fn locked_mail_text(account: &str) -> (String, String) {
    (
        "Neue E-Mail".into(),
        format!("Neue E-Mail im Konto {}", short(account, 60)),
    )
}

/// Anzeigename aus „Name <adresse>“.
fn mailkern_sender(from: &str) -> String {
    match from.split_once('<') {
        Some((name, _)) if !name.trim().is_empty() => name.trim().trim_matches('"').to_owned(),
        Some((_, addr)) => addr.trim_end_matches('>').trim().to_owned(),
        None => from.trim().to_owned(),
    }
}

fn short(s: &str, max: usize) -> String {
    let clean: String = s
        .chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .collect();
    if clean.chars().count() <= max {
        clean
    } else {
        format!("{}…", clean.chars().take(max - 1).collect::<String>())
    }
}

/// Fällige Erinnerungen: Zeitpunkt erreicht, höchstens [`LATE`] überfällig,
/// noch nicht gezeigt.
fn due<'a>(list: &'a [Rem], fired: &HashSet<(i64, i64)>, now: i64) -> Vec<&'a Rem> {
    list.iter()
        .filter(|r| r.at <= now && now - r.at < LATE && !fired.contains(&(r.at, r.start)))
        .collect()
}

// ---------------------------------------------------------------------------
// Laufzeit

#[derive(Clone, Debug)]
struct Rem {
    at: i64,
    start: i64,
    title: Option<String>,
    calendar: String,
}

struct Watchers {
    stop: twatch::Sender<bool>,
    targets: Vec<Target>,
    locked: bool,
}

#[derive(Default)]
struct Inner {
    prefs: NotifyPrefs,
    reminders: Vec<Rem>,
    fired: HashSet<(i64, i64)>,
    targets: Vec<Target>,
    watchers: Option<Watchers>,
    locked_mail: HashMap<String, i64>,
}

/// Zustand der Benachrichtigungen (im `AppState`).
#[derive(Default)]
pub struct Notifier {
    inner: Mutex<Inner>,
    tx: Mutex<Option<mpsc::UnboundedSender<(String, bool)>>>,
}

impl Notifier {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn config_dir(app: &AppHandle) -> Option<PathBuf> {
    app.path().app_config_dir().ok()
}

fn show(app: &AppHandle, title: &str, body: &str) {
    use tauri_plugin_notification::NotificationExt;
    let _ = app.notification().builder().title(title).body(body).show();
}

/// Zeigt eine Meldung mit Inhalt (Absender, Betreff, Termintitel) nur,
/// solange `session` gilt (#182). Die Prüfung läuft unter dem
/// Verbindungs-Mutex des Tresors ([`tresor::Vault::while_session`]); eine
/// Sperre kann nicht zwischen Prüfung und Anzeige fallen. `false`: nichts
/// angezeigt.
fn show_in_session(app: &AppHandle, session: u64, title: &str, body: &str) -> bool {
    let state = app.state::<Arc<AppState>>();
    let Some(vault) = state.vault() else {
        return false;
    };
    vault
        .while_session(session, || show(app, title, body))
        .is_ok()
}

fn unlocked(state: &AppState) -> bool {
    state.vault().is_some_and(|v| v.is_unlocked())
}

/// Start: Einstellungen und Hinweise laden, gesperrte Überwachung starten,
/// Zeitgeber für Erinnerungen und Sperrwechsel.
pub fn init(app: &AppHandle) {
    let state = app.state::<Arc<AppState>>();
    let dir = config_dir(app);
    let prefs = dir.as_deref().map(load_prefs).unwrap_or_default();
    let hints: Hints = dir
        .as_deref()
        .map(|d| read_json(&d.join(HINTS_FILE)))
        .unwrap_or_default();
    let (tx, rx) = mpsc::unbounded_channel();
    *state.notify.tx.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
    {
        let mut n = state.notify.lock();
        n.prefs = prefs;
        n.reminders = hints
            .reminders
            .iter()
            .take(5_000)
            .map(|r| Rem {
                at: r.at,
                start: r.start,
                title: None,
                calendar: short(&r.calendar, 100),
            })
            .collect();
        n.targets = hints
            .accounts
            .iter()
            .filter_map(HintAccount::target)
            .collect();
    }
    restart_watchers(app, true);
    spawn_dispatcher(app.clone(), rx);
    spawn_ticker(app.clone());
    spawn_lock_listener(app.clone());
}

/// Neu berechnen (nur entsperrt): Ziele, Erinnerungen, Hinweisdatei,
/// Überwachung. Aufruf nach Entsperren, Abgleichen, Änderungen, Einstellungen.
pub fn refresh(app: &AppHandle) {
    let state = app.state::<Arc<AppState>>();
    let Some(db) = state.vault().and_then(VaultDb::new) else {
        return;
    };
    if !unlocked(&state) {
        return;
    }
    let prefs = state.notify.lock().prefs.clone();
    let t = now();
    let tz = ical::system_zone();
    let targets: Vec<Target> = db
        .run(|c| {
            let mut out = Vec::new();
            for a in mailkern::account::list(c)? {
                let inbox = store::inbox_name(c, &a.id)?.unwrap_or_else(|| "INBOX".into());
                out.push(Target {
                    account_id: a.id,
                    name: a.name,
                    imap: a.imap,
                    username: a.username,
                    inbox,
                });
            }
            Ok(out)
        })
        .unwrap_or_default();
    let reminders: Vec<Rem> = if prefs.reminders {
        db.run(|c| dstore::reminders(c, t - LATE, t + HORIZON, prefs.default_alarm, &tz))
            .unwrap_or_default()
            .into_iter()
            .map(|r| Rem {
                at: r.at,
                start: r.start,
                title: Some(r.title),
                calendar: r.calendar,
            })
            .collect()
    } else {
        Vec::new()
    };
    let hints = Hints {
        accounts: if prefs.mail_locked && state.creds.persistent() {
            targets.iter().map(HintAccount::from_target).collect()
        } else {
            Vec::new()
        },
        reminders: if prefs.reminders && prefs.reminders_locked {
            reminders
                .iter()
                .map(|r| HintReminder {
                    at: r.at,
                    start: r.start,
                    calendar: r.calendar.clone(),
                })
                .collect()
        } else {
            Vec::new()
        },
    };
    if let Some(dir) = config_dir(app) {
        let _ = write_json(&dir, HINTS_FILE, &hints);
    }
    {
        let mut n = state.notify.lock();
        n.reminders = reminders;
        n.targets = targets;
    }
    restart_watchers(app, false);
}

/// Nach dem Sperren: Titel verwerfen, Überwachung im gesperrten Modus.
fn on_lock(app: &AppHandle) {
    let state = app.state::<Arc<AppState>>();
    {
        let mut n = state.notify.lock();
        let keep = n.prefs.reminders && n.prefs.reminders_locked;
        if keep {
            for r in &mut n.reminders {
                r.title = None;
            }
        } else {
            n.reminders.clear();
        }
    }
    restart_watchers(app, true);
}

/// Nach dem Zurücksetzen des Tresors: Hinweisdatei löschen, Ziele und
/// Erinnerungen verwerfen, Überwachung beenden.
pub fn forget(app: &AppHandle) {
    let state = app.state::<Arc<AppState>>();
    {
        let mut n = state.notify.lock();
        n.targets.clear();
        n.reminders.clear();
    }
    if let Some(dir) = config_dir(app) {
        for f in [HINTS_FILE.to_owned(), format!("{HINTS_FILE}.tmp")] {
            let _ = std::fs::remove_file(dir.join(f));
        }
    }
    restart_watchers(app, true);
}

/// Überwachung (neu) starten, wenn sich Ziele oder Modus geändert haben.
fn restart_watchers(app: &AppHandle, locked: bool) {
    let state = app.state::<Arc<AppState>>();
    let mut n = state.notify.lock();
    let wanted: Vec<Target> = if locked {
        if n.prefs.mail_locked && state.creds.persistent() {
            n.targets.clone()
        } else {
            Vec::new()
        }
    } else {
        n.targets.clone()
    };
    if let Some(w) = &n.watchers
        && w.locked == locked
        && w.targets == wanted
    {
        return;
    }
    if let Some(w) = n.watchers.take() {
        let _ = w.stop.send(true);
    }
    if wanted.is_empty() {
        return;
    }
    let (stop, rx) = twatch::channel(false);
    let Some(tx) = state
        .notify
        .tx
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
    else {
        return;
    };
    for t in &wanted {
        let (t, rx, tx, app) = (t.clone(), rx.clone(), tx.clone(), app.clone());
        tauri::async_runtime::spawn(async move { watch_loop(app, t, rx, tx, locked).await });
    }
    n.watchers = Some(Watchers {
        stop,
        targets: wanted,
        locked,
    });
}

/// Hält die Überwachung eines Posteingangs aufrecht (mit Wartezeit nach
/// Fehlern), bis sie gestoppt wird.
async fn watch_loop(
    app: AppHandle,
    t: Target,
    mut stop: twatch::Receiver<bool>,
    tx: mpsc::UnboundedSender<(String, bool)>,
    locked: bool,
) {
    let mut backoff = Duration::from_secs(30);
    loop {
        if *stop.borrow() {
            return;
        }
        let state = app.state::<Arc<AppState>>();
        let key = CredentialKey::imap(&t.account_id, &t.imap, &t.username);
        // Gesperrt nur über den ausdrücklich erlaubten Sonderpfad (#183):
        // direkt aus dem Schlüsselbund, ohne Zwischenspeicher.
        let loaded = if locked {
            state.creds_cache.load_unattended(&key)
        } else {
            state.creds.load(&key)
        };
        let Ok(Some(password)) = loaded else {
            return; // ohne Zugangsdaten keine Überwachung
        };
        let id = t.account_id.clone();
        let tx2 = tx.clone();
        let r = watch::watch_inbox(
            &t,
            &password,
            &state.trust,
            watch::POLL,
            || {
                let _ = tx2.send((id.clone(), locked));
            },
            stop.clone(),
        )
        .await;
        drop(password);
        match r {
            Ok(()) => return,
            // Abgelehnte Anmeldung: nicht wiederholt versuchen.
            Err(mailkern::Error::LoginRejected) => return,
            Err(_) => {}
        }
        tokio::select! {
            _ = tokio::time::sleep(backoff) => {}
            _ = stop.changed() => {}
        }
        backoff = (backoff * 2).min(Duration::from_secs(600));
    }
}

/// Verarbeitet „neue Mail“-Meldungen der Überwachung.
fn spawn_dispatcher(app: AppHandle, mut rx: mpsc::UnboundedReceiver<(String, bool)>) {
    tauri::async_runtime::spawn(async move {
        while let Some((account, locked)) = rx.recv().await {
            let state = app.state::<Arc<AppState>>();
            if locked {
                if unlocked(&state) {
                    continue; // veraltete Meldung aus der gesperrten Phase
                }
                let (allowed, name) = {
                    let mut n = state.notify.lock();
                    let t = now();
                    let last = n.locked_mail.get(&account).copied().unwrap_or(0);
                    let ok = n.prefs.mail_locked && t - last >= LOCKED_MAIL_GAP;
                    if ok {
                        n.locked_mail.insert(account.clone(), t);
                    }
                    let name = n
                        .targets
                        .iter()
                        .find(|x| x.account_id == account)
                        .map(|x| x.name.clone());
                    (ok, name)
                };
                if allowed && let Some(name) = name {
                    let (title, body) = locked_mail_text(&name);
                    show(&app, &title, &body);
                }
            } else if unlocked(&state) {
                // Sofort abgleichen; die Meldung mit Absender und Betreff
                // erzeugt der Abgleich.
                let app2 = app.clone();
                tauri::async_runtime::spawn(async move {
                    let st = app2.state::<Arc<AppState>>();
                    let _ = crate::mail::run_sync(&app2, &st, &account).await;
                });
            }
        }
    });
}

/// Erinnerungen prüfen; entsperrt stündlich neu berechnen.
fn spawn_ticker(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut last_refresh = 0i64;
        loop {
            tick.tick().await;
            let state = app.state::<Arc<AppState>>();
            let t = now();
            if unlocked(&state) && t - last_refresh >= 60 {
                last_refresh = t;
                refresh(&app);
            }
            // #182: Titel nur für die Sitzung, in der sie gelesen wurden.
            let session = state.vault().and_then(|v| v.current_session());
            let is_unlocked = session.is_some();
            let fire: Vec<((String, String), (String, String))> = {
                let mut n = state.notify.lock();
                if !n.prefs.reminders || (!is_unlocked && !n.prefs.reminders_locked) {
                    continue;
                }
                let list: Vec<Rem> = due(&n.reminders, &n.fired, t)
                    .into_iter()
                    .cloned()
                    .collect();
                for r in &list {
                    n.fired.insert((r.at, r.start));
                }
                n.fired.retain(|(at, _)| t - at < 86_400);
                let locked_ok = n.prefs.reminders_locked;
                list.iter()
                    .filter(|_| is_unlocked || locked_ok)
                    .map(|r| {
                        let title = if is_unlocked {
                            r.title.as_deref()
                        } else {
                            None
                        };
                        (
                            reminder_text(title, &r.calendar, r.start, t),
                            reminder_text(None, &r.calendar, r.start, t),
                        )
                    })
                    .collect()
            };
            let locked_ok = state.notify.lock().prefs.reminders_locked;
            for ((title, body), (plain_title, plain_body)) in fire {
                let shown = match session {
                    Some(s) => show_in_session(&app, s, &title, &body),
                    None => {
                        show(&app, &title, &body);
                        true
                    }
                };
                // Inzwischen gesperrt: höchstens die Meldung ohne Titel.
                if !shown && locked_ok {
                    show(&app, &plain_title, &plain_body);
                }
            }
        }
    });
}

/// Reagiert auf Sperren (Zähler `lock_gen`).
fn spawn_lock_listener(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut rx = app.state::<Arc<AppState>>().lock_gen.subscribe();
        while rx.changed().await.is_ok() {
            on_lock(&app);
        }
    });
}

/// Nach einem Mail-Abgleich: neue ungelesene Nachrichten im Posteingang
/// melden. `session`: Sitzung, in der Absender und Betreff gelesen wurden;
/// nach einer Sperre (auch nach erneutem Entsperren) erscheint nichts (#182).
pub fn new_mail(
    app: &AppHandle,
    session: u64,
    account_name: &str,
    total: i64,
    list: &[(String, String)],
) {
    let state = app.state::<Arc<AppState>>();
    if total <= 0 || !state.notify.lock().prefs.mail {
        return;
    }
    if !crate::session_current(&state, session) {
        return;
    }
    let (title, body) = mail_text(account_name, total, list);
    show_in_session(app, session, &title, &body);
}

// ---------------------------------------------------------------------------
// Befehle

#[tauri::command]
pub fn notify_preferences_get(state: State<'_, Arc<AppState>>) -> NotifyPrefs {
    state.notify.lock().prefs.clone()
}

#[tauri::command]
pub fn notify_preferences_set(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    prefs: NotifyPrefs,
) -> CmdResult<NotifyPrefs> {
    if !unlocked(&state) {
        return Err(tresor::Error::Locked.to_string());
    }
    let prefs = prefs.sanitized();
    let dir = config_dir(&app).ok_or("Konfigurationsordner nicht verfügbar.")?;
    write_json(&dir, PREFS_FILE, &prefs)
        .map_err(|_| "Einstellung kann nicht gespeichert werden.".to_owned())?;
    state.notify.lock().prefs = prefs.clone();
    refresh(&app);
    Ok(prefs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texte_gesperrt_ohne_inhalt() {
        let (t, b) = reminder_text(None, "Arbeit", 1_000 + 15 * 60, 1_000);
        assert_eq!(t, "Termin");
        assert_eq!(b, "Termin im Kalender Arbeit findet in 15 Minuten statt");
        assert_eq!(locked_mail_text("Privat").1, "Neue E-Mail im Konto Privat");
        let (t, b) = reminder_text(Some("Abstimmung"), "Arbeit", 1_000 + 3600, 1_000);
        assert_eq!(t, "Termin: Abstimmung");
        assert_eq!(b, "Kalender Arbeit – beginnt in 60 Minuten");
        assert!(
            reminder_text(None, "A", 1_000, 1_030)
                .1
                .ends_with("beginnt jetzt")
        );
    }

    #[test]
    fn mail_texte() {
        let one = vec![(
            "Bob Beispiel <bob@example.org>".to_owned(),
            "Angebot".to_owned(),
        )];
        assert_eq!(
            mail_text("Privat", 1, &one),
            (
                "Neue E-Mail – Privat".into(),
                "Bob Beispiel: Angebot".into()
            )
        );
        let many = vec![
            ("<carol@example.org>".to_owned(), "A".to_owned()),
            ("Dave <dave@example.org>".to_owned(), "B\u{7}".to_owned()),
        ];
        let (t, b) = mail_text("Privat", 5, &many);
        assert_eq!(t, "5 neue E-Mails – Privat");
        assert_eq!(b, "carol@example.org: A\nDave: B");
        assert_eq!(short(&"x".repeat(200), 10).chars().count(), 10);
    }

    #[test]
    fn faellige_erinnerungen() {
        let r = |at, start| Rem {
            at,
            start,
            title: None,
            calendar: "K".into(),
        };
        let list = vec![r(100, 1000), r(200, 1100), r(100 - LATE - 1, 50)];
        let mut fired = HashSet::new();
        assert!(due(&list, &fired, 99).is_empty());
        assert_eq!(due(&list, &fired, 150).len(), 1);
        fired.insert((100, 1000));
        assert!(due(&list, &fired, 150).is_empty());
        // Zu spät (z. B. nach Ruhezustand): nicht mehr zeigen.
        assert_eq!(due(&list, &HashSet::new(), 250).len(), 2);
    }

    #[test]
    fn einstellungen_und_hinweise_pruefen() {
        let p = NotifyPrefs {
            default_alarm: Some(7),
            ..Default::default()
        };
        assert_eq!(p.sanitized().default_alarm, None);
        let d = NotifyPrefs::default();
        assert!(d.mail && d.mail_locked && d.reminders && d.reminders_locked);
        assert_eq!(d.default_alarm, None);
        let ok = HintAccount {
            id: "a".into(),
            name: "Privat".into(),
            host: "imap.example.org".into(),
            port: 993,
            security: "tls".into(),
            username: "alice@example.org".into(),
            inbox: "INBOX".into(),
        };
        assert!(ok.target().is_some());
        assert_eq!(HintAccount::from_target(&ok.target().unwrap()), ok);
        for bad in [
            HintAccount {
                security: "plain".into(),
                ..ok.clone()
            },
            HintAccount {
                host: "a\r\nb".into(),
                ..ok.clone()
            },
            HintAccount {
                inbox: String::new(),
                ..ok.clone()
            },
        ] {
            assert!(bad.target().is_none());
        }
        // Kaputte Datei: Standardwerte.
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(PREFS_FILE), b"{kaputt").unwrap();
        assert_eq!(load_prefs(dir.path()), NotifyPrefs::default());
        write_json(dir.path(), HINTS_FILE, &Hints::default()).unwrap();
        let h: Hints = read_json(&dir.path().join(HINTS_FILE));
        assert_eq!(h, Hints::default());
    }
}
