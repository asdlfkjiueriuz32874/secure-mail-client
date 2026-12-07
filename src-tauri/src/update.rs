//! Aktualisierung beim Start (Feature 28).
//!
//! Ablauf:
//! 1. Beim Start (vor dem Entsperren) wird ein bereits geladenes Update
//!    erneut per SHA-256 geprüft und installiert; danach startet die neue
//!    Version an Stelle der alten. Schlägt das fehl, läuft die bisherige
//!    Version weiter und der Grund wird angezeigt (kein erneuter Versuch für
//!    diese Version).
//! 2. Danach wird im Hintergrund einmal nach einem neueren Release gesucht
//!    und dessen Datei geladen und geprüft (`mailkern::update`). Die
//!    Oberfläche zeigt einen dezenten Hinweis; installiert wird erst beim
//!    nächsten, vom Nutzer ausgelösten Start.
//!
//! Installationsarten: macOS `.app` (Bundle im selben Ordner austauschen),
//! Windows NSIS-Setup (`/P /R /UPDATE`), Linux AppImage (Datei ersetzen),
//! Linux-Archiv (`install.sh` nach `~/.local`). Ein Debian-Paket braucht
//! root: es wird nur geladen und auf Wunsch mit dem Paketinstaller des
//! Systems geöffnet. Entwicklungsbuilds und unbekannte Installationsarten
//! suchen nicht nach Updates.
//!
//! Dateipfade bestimmt nur dieser Kern; Werte aus dem Release steuern keinen
//! Pfad (Dateiname nach festem Schema, siehe `mailkern::update::staged`).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use mailkern::update::{self, Source, Staged, Target, Version};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::CmdResult;

/// Ereignis an die Oberfläche bei jeder Statusänderung.
pub const EVENT: &str = "aktualisierung";
/// Einstellung im Konfigurationsordner (keine Maildaten).
const SETTINGS_FILE: &str = "aktualisierung.json";
/// Name der App im macOS-Archiv der Release-Action.
const MAC_APP: &str = "Secure Mailclient.app";
const BINARY: &str = "secure-mail-client";

/// Zustand der Aktualisierung für die Oberfläche.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", tag = "state")]
pub enum UpdateState {
    /// Noch nichts geprüft.
    #[default]
    Idle,
    /// Entwicklungsbuild oder Installationsart ohne Update-Paket.
    Unsupported,
    /// Suche beim Start ist abgeschaltet.
    Off,
    Checking,
    /// Neueste Version läuft.
    Current,
    Downloading {
        version: String,
    },
    /// Geladen und geprüft, wird beim nächsten Start installiert.
    Ready {
        version: String,
    },
    /// Geladen und geprüft, Installation von Hand (Debian-Paket).
    Manual {
        version: String,
    },
    /// Installation beim Start ist fehlgeschlagen.
    Failed {
        version: String,
        reason: String,
    },
    /// Suche oder Download fehlgeschlagen (z. B. offline).
    Error {
        reason: String,
    },
}

#[derive(Default)]
pub struct Updates {
    state: Mutex<UpdateState>,
    /// Suche nach dem Start: laufende Version, Installationsart, Ordner.
    check: Mutex<Option<(Version, Target, PathBuf)>>,
}

impl Updates {
    fn get(&self) -> UpdateState {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    fn set(&self, s: UpdateState) {
        *self.state.lock().unwrap_or_else(|e| e.into_inner()) = s;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Settings {
    check_on_start: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            check_on_start: true,
        }
    }
}

fn load_settings(dir: &Path) -> Settings {
    std::fs::read(dir.join(SETTINGS_FILE))
        .ok()
        .filter(|d| d.len() <= 1024)
        .and_then(|d| serde_json::from_slice(&d).ok())
        .unwrap_or_default()
}

fn store_settings(dir: &Path, s: Settings) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!("{SETTINGS_FILE}.tmp"));
    std::fs::write(
        &tmp,
        serde_json::to_vec_pretty(&s).map_err(std::io::Error::other)?,
    )?;
    std::fs::rename(&tmp, dir.join(SETTINGS_FILE))
}

// ------------------------------------------------------------------ Erkennen

/// `.app`-Bundle zu `…/X.app/Contents/MacOS/<programm>`.
fn bundle_of(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let bundle = contents.parent()?;
    (macos.file_name()? == "MacOS"
        && contents.file_name()? == "Contents"
        && bundle.extension()? == "app")
        .then(|| bundle.to_path_buf())
}

/// Installationsart aus Betriebssystem, Programmpfad und Umgebung.
fn detect_with(
    os: &str,
    exe: &Path,
    appimage: Option<&Path>,
    home: Option<&Path>,
    exists: impl Fn(&Path) -> bool,
) -> Option<Target> {
    match os {
        "macos" => {
            let bundle = bundle_of(exe)?;
            // Von macOS verschoben gestartet (App Translocation): Austausch
            // im Original-Ordner ist nicht möglich.
            (!bundle.to_string_lossy().contains("/AppTranslocation/"))
                .then_some(Target::MacUniversal)
        }
        // NSIS legt das Deinstallationsprogramm neben das Programm.
        "windows" => exists(&exe.parent()?.join("uninstall.exe")).then_some(Target::WindowsSetup),
        "linux" => {
            if appimage.is_some_and(|p| p.is_absolute()) {
                return Some(Target::LinuxAppImage);
            }
            if home.is_some_and(|h| exe == h.join(".local/bin").join(BINARY)) {
                return Some(Target::LinuxTarball);
            }
            (exe == Path::new("/usr/bin").join(BINARY)).then_some(Target::LinuxDeb)
        }
        _ => None,
    }
}

fn detect() -> Option<Target> {
    let exe = std::env::current_exe().ok()?;
    let exe = std::fs::canonicalize(&exe).unwrap_or(exe);
    let appimage = std::env::var_os("APPIMAGE").map(PathBuf::from);
    let home = std::env::var_os("HOME").map(PathBuf::from);
    detect_with(
        std::env::consts::OS,
        &exe,
        appimage.as_deref(),
        home.as_deref(),
        |p| p.is_file(),
    )
}

fn current_version(app: &AppHandle) -> Option<Version> {
    let v = Version::parse(&app.package_info().version.to_string())?;
    // Entwicklungsbuilds (0.0.0 bzw. Debug) suchen nicht nach Updates.
    (!cfg!(debug_assertions) && v != Version(0, 0, 0)).then_some(v)
}

fn update_dir(app: &AppHandle) -> Option<PathBuf> {
    Some(app.path().app_local_data_dir().ok()?.join("update"))
}

// ------------------------------------------------------------------ Start

/// Beim Start aufrufen (vor allem anderen): installiert ein geladenes
/// Update (startet dann neu) und merkt sich, ob danach gesucht wird.
pub fn at_start(app: &AppHandle) {
    app.manage(Updates::default());
    let updates = app.state::<Updates>();
    let (Some(current), Some(target), Some(dir)) =
        (current_version(app), detect(), update_dir(app))
    else {
        updates.set(UpdateState::Unsupported);
        return;
    };
    if let Some(s) = update::staged(&dir) {
        match pending(&s, current, target) {
            Pending::Discard => update::clear(&dir),
            Pending::Keep(state) => updates.set(state),
            Pending::Install => match update::verify(&dir, &s) {
                Err(_) => update::clear(&dir),
                Ok(file) => {
                    let identifier = app.config().identifier.clone();
                    // Die neue Version startet an Stelle dieser; die Sperre
                    // gegen eine zweite Instanz vorher freigeben (sonst hielte
                    // sie die neue Version für eine zweite Instanz).
                    tauri_plugin_single_instance::destroy(app);
                    // Kehrt nur bei einem Fehler zurück.
                    let reason = install(target, &file, &dir, &s, &identifier);
                    update::mark_failed(&dir, &s, &reason);
                    updates.set(UpdateState::Failed {
                        version: s.version.clone(),
                        reason,
                    });
                }
            },
        }
    } else {
        // Reste eines abgebrochenen Downloads.
        update::clear(&dir);
    }
    let enabled = app
        .path()
        .app_config_dir()
        .map(|d| load_settings(&d).check_on_start)
        .unwrap_or(false);
    if !enabled {
        if updates.get() == UpdateState::Idle {
            updates.set(UpdateState::Off);
        }
        return;
    }
    *updates.check.lock().unwrap_or_else(|e| e.into_inner()) = Some((current, target, dir));
}

/// Startet die Suche im Hintergrund (einmal je Programmlauf). Erst nach
/// `relay::init` aufrufen, damit die Abfrage über einen eingestellten
/// Relay läuft und nie direkt.
pub fn spawn_check(app: &AppHandle) {
    let Some((current, target, dir)) = app
        .state::<Updates>()
        .check
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
    else {
        return;
    };
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        check_and_download(&app, current, target, &dir).await;
    });
}

#[derive(Debug, PartialEq, Eq)]
enum Pending {
    Discard,
    Keep(UpdateState),
    Install,
}

/// Was mit einem geladenen Update beim Start geschieht.
fn pending(s: &Staged, current: Version, target: Target) -> Pending {
    let Some(v) = s.version() else {
        return Pending::Discard;
    };
    // Schon installiert, veraltet oder für eine andere Installationsart.
    if v <= current || s.target != target {
        return Pending::Discard;
    }
    if let Some(reason) = &s.failed {
        return Pending::Keep(UpdateState::Failed {
            version: s.version.clone(),
            reason: reason.clone(),
        });
    }
    if target == Target::LinuxDeb {
        return Pending::Keep(UpdateState::Manual {
            version: s.version.clone(),
        });
    }
    Pending::Install
}

fn publish(app: &AppHandle, s: UpdateState) {
    app.state::<Updates>().set(s.clone());
    let _ = app.emit(EVENT, s);
}

async fn check_and_download(app: &AppHandle, current: Version, target: Target, dir: &Path) {
    let before = app.state::<Updates>().get();
    publish(app, UpdateState::Checking);
    let source = Source::github();
    let release = match update::check(&source, current, target).await {
        Ok(r) => r,
        Err(e) => {
            publish(
                app,
                keep_or(
                    before,
                    UpdateState::Error {
                        reason: e.to_string(),
                    },
                ),
            );
            return;
        }
    };
    let Some(release) = release else {
        publish(app, keep_or(before, UpdateState::Current));
        return;
    };
    // Diese Version liegt schon bereit (von Hand) oder ist fehlgeschlagen.
    if let Some(s) = update::staged(dir)
        && s.version() == Some(release.version)
    {
        publish(app, keep_or(before, UpdateState::Current));
        return;
    }
    let version = release.version.to_string();
    publish(
        app,
        UpdateState::Downloading {
            version: version.clone(),
        },
    );
    match update::download(&source, &release, dir).await {
        Ok(_) if target == Target::LinuxDeb => publish(app, UpdateState::Manual { version }),
        Ok(_) => publish(app, UpdateState::Ready { version }),
        Err(e) => {
            update::clear(dir);
            publish(
                app,
                UpdateState::Error {
                    reason: e.to_string(),
                },
            );
        }
    }
}

/// Ein Zustand aus dem Start (bereit, fehlgeschlagen) bleibt sichtbar.
fn keep_or(before: UpdateState, other: UpdateState) -> UpdateState {
    match before {
        UpdateState::Manual { .. } | UpdateState::Failed { .. } => before,
        _ => other,
    }
}

// ------------------------------------------------------------------ Installieren

/// Installiert das geprüfte Update und startet die neue Version. Kehrt nur
/// mit einem Fehlergrund zurück; die bisherige Version bleibt dann intakt.
fn install(target: Target, file: &Path, dir: &Path, s: &Staged, identifier: &str) -> String {
    let result = match target {
        Target::MacUniversal => install_mac(file, dir, s, identifier),
        Target::LinuxAppImage => install_appimage(file),
        Target::LinuxTarball => install_tarball(file, dir, s),
        Target::WindowsSetup => install_windows(file),
        Target::LinuxDeb => Err("Debian-Pakete werden von Hand installiert".to_owned()),
    };
    match result {
        Ok(exe) => restart_into(&exe),
        Err(e) => e,
    }
}

/// Neue Version an Stelle dieses Prozesses starten (gleiche Argumente).
fn restart_into(exe: &Path) -> String {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let e = Command::new(exe).args(&args).exec();
        format!("Neustart fehlgeschlagen: {e}")
    }
    #[cfg(not(unix))]
    {
        match Command::new(exe).args(&args).spawn() {
            Ok(_) => std::process::exit(0),
            Err(e) => format!("Neustart fehlgeschlagen: {e}"),
        }
    }
}

fn tar() -> &'static str {
    ["/usr/bin/tar", "/bin/tar"]
        .into_iter()
        .find(|p| Path::new(p).is_file())
        .unwrap_or("tar")
}

/// Entpackt ein `.tar.gz` in einen neuen, leeren Ordner.
fn extract(file: &Path, dest: &Path) -> Result<(), String> {
    let _ = std::fs::remove_dir_all(dest);
    std::fs::create_dir_all(dest)
        .map_err(|_| "keine Schreibrechte im Programmordner".to_owned())?;
    let status = Command::new(tar())
        .arg("-xzf")
        .arg(file)
        .arg("-C")
        .arg(dest)
        .stderr(std::process::Stdio::null())
        .status()
        .map_err(|_| "tar ist nicht verfügbar".to_owned())?;
    if status.success() {
        Ok(())
    } else {
        Err("das Archiv ließ sich nicht entpacken".to_owned())
    }
}

/// Wert eines Schlüssels aus einer XML-Info.plist (`<key>K</key><string>V</string>`).
fn plist_value<'a>(xml: &'a str, key: &str) -> Option<&'a str> {
    let at = xml.find(&format!("<key>{key}</key>"))?;
    let rest = xml[at..].split_once("</key>")?.1.trim_start();
    let rest = rest.strip_prefix("<string>")?;
    Some(rest.split_once("</string>")?.0)
}

fn check_bundle(app: &Path, identifier: &str, version: &str) -> Result<(), String> {
    let plist = std::fs::read(app.join("Contents/Info.plist"))
        .ok()
        .filter(|d| d.len() <= 1024 * 1024)
        .and_then(|d| String::from_utf8(d).ok())
        .ok_or("Info.plist fehlt im Paket")?;
    if plist_value(&plist, "CFBundleIdentifier") != Some(identifier)
        || plist_value(&plist, "CFBundleShortVersionString") != Some(version)
    {
        return Err("das Paket gehört nicht zu dieser App oder Version".to_owned());
    }
    if !app.join("Contents/MacOS").join(BINARY).is_file() {
        return Err("das Programm fehlt im Paket".to_owned());
    }
    Ok(())
}

fn install_mac(file: &Path, _dir: &Path, s: &Staged, identifier: &str) -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|_| "Programmpfad unbekannt".to_owned())?;
    let bundle = bundle_of(&exe).ok_or("kein App-Bundle")?;
    let parent = bundle.parent().ok_or("kein Programmordner")?;
    // Im selben Ordner entpacken: Umbenennen bleibt auf einem Laufwerk.
    let tmp = parent.join(format!(".secure-mail-client-neu-{}", s.version));
    extract(file, &tmp)?;
    let result = swap_bundle(&tmp.join(MAC_APP), &bundle, &s.version, identifier);
    let _ = std::fs::remove_dir_all(&tmp);
    result?;
    Ok(bundle
        .join("Contents/MacOS")
        .join(exe.file_name().ok_or("kein Programmname")?))
}

/// Tauscht `bundle` gegen `new` aus; bei einem Fehler bleibt das alte.
fn swap_bundle(new: &Path, bundle: &Path, version: &str, identifier: &str) -> Result<(), String> {
    check_bundle(new, identifier, version)?;
    let parent = bundle.parent().ok_or("kein Programmordner")?;
    let old = parent.join(format!(".secure-mail-client-alt-{version}"));
    let _ = std::fs::remove_dir_all(&old);
    std::fs::rename(bundle, &old)
        .map_err(|_| "keine Schreibrechte im Programmordner".to_owned())?;
    if std::fs::rename(new, bundle).is_err() {
        let _ = std::fs::rename(&old, bundle);
        return Err("die neue Version ließ sich nicht ablegen".to_owned());
    }
    let _ = std::fs::remove_dir_all(&old);
    Ok(())
}

/// Ersetzt `dest` durch `src` (Kopie daneben, dann Umbenennen).
fn replace_file(src: &Path, dest: &Path) -> Result<(), String> {
    let name = dest.file_name().ok_or("kein Dateiname")?.to_string_lossy();
    let tmp = dest.with_file_name(format!(".{name}.neu"));
    std::fs::copy(src, &tmp).map_err(|_| "keine Schreibrechte im Programmordner".to_owned())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755));
    }
    std::fs::rename(&tmp, dest).map_err(|_| {
        let _ = std::fs::remove_file(&tmp);
        "keine Schreibrechte im Programmordner".to_owned()
    })
}

fn install_appimage(file: &Path) -> Result<PathBuf, String> {
    let dest = std::env::var_os("APPIMAGE")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute() && p.is_file())
        .ok_or("AppImage nicht gefunden")?;
    replace_file(file, &dest)?;
    Ok(dest)
}

fn install_tarball(file: &Path, dir: &Path, s: &Staged) -> Result<PathBuf, String> {
    let dest = dir.join("entpackt");
    extract(file, &dest)?;
    let script = dest
        .join(format!("Secure-Mailclient-{}-linux-x86_64", s.version))
        .join("install.sh");
    if !script.is_file() {
        return Err("install.sh fehlt im Archiv".to_owned());
    }
    let ok = Command::new("/bin/sh")
        .arg(&script)
        .status()
        .is_ok_and(|st| st.success());
    let _ = std::fs::remove_dir_all(&dest);
    if !ok {
        return Err("install.sh ist fehlgeschlagen".to_owned());
    }
    std::env::current_exe().map_err(|_| "Programmpfad unbekannt".to_owned())
}

fn install_windows(file: &Path) -> Result<PathBuf, String> {
    // Wie tauri-plugin-updater: passiv installieren, danach neu starten.
    Command::new(file)
        .args(["/P", "/R", "/UPDATE"])
        .spawn()
        .map_err(|_| "das Installationsprogramm ließ sich nicht starten".to_owned())?;
    std::process::exit(0)
}

// ------------------------------------------------------------------ Befehle

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    enabled: bool,
    status: UpdateState,
}

fn info(app: &AppHandle) -> UpdateInfo {
    let enabled = app
        .path()
        .app_config_dir()
        .map(|d| load_settings(&d).check_on_start)
        .unwrap_or(true);
    UpdateInfo {
        enabled,
        status: app.state::<Updates>().get(),
    }
}

#[tauri::command]
pub fn update_status(app: AppHandle) -> UpdateInfo {
    info(&app)
}

/// Suche beim Start ein- oder ausschalten (wirkt ab dem nächsten Start).
#[tauri::command]
pub fn update_set_enabled(app: AppHandle, enabled: bool) -> CmdResult<UpdateInfo> {
    let dir = app
        .path()
        .app_config_dir()
        .map_err(|_| "Interner Fehler.".to_owned())?;
    store_settings(
        &dir,
        Settings {
            check_on_start: enabled,
        },
    )
    .map_err(|_| "Die Einstellung ließ sich nicht speichern.".to_owned())?;
    Ok(info(&app))
}

/// Neustart, um ein bereitliegendes Update zu installieren.
#[tauri::command]
pub fn update_restart(app: AppHandle, updates: State<'_, Updates>) -> CmdResult<()> {
    if !matches!(updates.get(), UpdateState::Ready { .. }) {
        return Err("Es liegt kein Update bereit.".to_owned());
    }
    app.restart()
}

/// Öffnet ein geladenes Debian-Paket mit dem Paketinstaller des Systems.
#[tauri::command]
pub fn update_open_package(app: AppHandle, updates: State<'_, Updates>) -> CmdResult<()> {
    use tauri_plugin_opener::OpenerExt;
    if !matches!(updates.get(), UpdateState::Manual { .. }) {
        return Err("Es liegt kein Paket bereit.".to_owned());
    }
    let dir = update_dir(&app).ok_or("Interner Fehler.")?;
    let s = update::staged(&dir).ok_or("Es liegt kein Paket bereit.")?;
    let file = update::verify(&dir, &s).map_err(|e| e.to_string())?;
    app.opener()
        .open_path(file.to_string_lossy(), None::<&str>)
        .map_err(|_| "Das Paket ließ sich nicht öffnen.".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn staged(version: &str, target: Target) -> Staged {
        Staged {
            version: version.into(),
            target,
            file: target.asset_name(Version::parse(version).unwrap_or(Version(0, 0, 0))),
            sha256: "0".repeat(64),
            failed: None,
        }
    }

    #[test]
    fn installationsart_erkennen() {
        let none = |_: &Path| false;
        let mac =
            Path::new("/Applications/Secure Mailclient.app/Contents/MacOS/secure-mail-client");
        assert_eq!(
            detect_with("macos", mac, None, None, none),
            Some(Target::MacUniversal)
        );
        assert_eq!(
            bundle_of(mac).as_deref(),
            Some(Path::new("/Applications/Secure Mailclient.app"))
        );
        let moved = Path::new(
            "/private/var/folders/x/AppTranslocation/ABC/d/Secure Mailclient.app/Contents/MacOS/secure-mail-client",
        );
        assert_eq!(detect_with("macos", moved, None, None, none), None);
        assert_eq!(
            detect_with(
                "macos",
                Path::new("/usr/local/bin/secure-mail-client"),
                None,
                None,
                none
            ),
            None
        );

        let win = Path::new("C:/Users/a/AppData/Local/Secure Mailclient/secure-mail-client.exe");
        assert_eq!(detect_with("windows", win, None, None, none), None);
        assert_eq!(
            detect_with("windows", win, None, None, |_| true),
            Some(Target::WindowsSetup)
        );

        // Linux-Pfade nur unter Unix prüfen (unter Windows ist „/home/…“
        // kein absoluter Pfad).
        #[cfg(unix)]
        {
            let home = Path::new("/home/alice");
            let tmp_mount = Path::new("/tmp/.mount_SecureX/usr/bin/secure-mail-client");
            let app_image = Path::new("/home/alice/Programme/Secure.AppImage");
            assert_eq!(
                detect_with("linux", tmp_mount, Some(app_image), Some(home), none),
                Some(Target::LinuxAppImage)
            );
            assert_eq!(
                detect_with(
                    "linux",
                    tmp_mount,
                    Some(Path::new("relativ.AppImage")),
                    Some(home),
                    none
                ),
                None
            );
            assert_eq!(
                detect_with(
                    "linux",
                    Path::new("/home/alice/.local/bin/secure-mail-client"),
                    None,
                    Some(home),
                    none
                ),
                Some(Target::LinuxTarball)
            );
            assert_eq!(
                detect_with(
                    "linux",
                    Path::new("/usr/bin/secure-mail-client"),
                    None,
                    Some(home),
                    none
                ),
                Some(Target::LinuxDeb)
            );
            // Entwicklungs- oder unbekannter Ort: keine Updates.
            assert_eq!(
                detect_with(
                    "linux",
                    Path::new("/home/alice/src/target/release/secure-mail-client"),
                    None,
                    Some(home),
                    none
                ),
                None
            );
        }
        assert_eq!(detect_with("freebsd", mac, None, None, none), None);
    }

    #[test]
    fn geladenes_update_beim_start() {
        let cur = Version(0, 0, 20);
        let t = Target::LinuxAppImage;
        assert_eq!(pending(&staged("0.0.21", t), cur, t), Pending::Install);
        // Schon installiert oder älter: verwerfen.
        assert_eq!(pending(&staged("0.0.20", t), cur, t), Pending::Discard);
        assert_eq!(pending(&staged("0.0.19", t), cur, t), Pending::Discard);
        // Andere Installationsart: verwerfen.
        assert_eq!(
            pending(&staged("0.0.21", Target::LinuxTarball), cur, t),
            Pending::Discard
        );
        // Fehlgeschlagen: nicht erneut versuchen.
        let mut f = staged("0.0.21", t);
        f.failed = Some("keine Schreibrechte".into());
        assert_eq!(
            pending(&f, cur, t),
            Pending::Keep(UpdateState::Failed {
                version: "0.0.21".into(),
                reason: "keine Schreibrechte".into()
            })
        );
        // Debian-Paket: nur Hinweis.
        let d = Target::LinuxDeb;
        assert_eq!(
            pending(&staged("0.0.21", d), cur, d),
            Pending::Keep(UpdateState::Manual {
                version: "0.0.21".into()
            })
        );
    }

    #[test]
    fn hinweis_vom_start_bleibt_sichtbar() {
        let failed = UpdateState::Failed {
            version: "0.0.21".into(),
            reason: "x".into(),
        };
        assert_eq!(keep_or(failed.clone(), UpdateState::Current), failed);
        assert_eq!(
            keep_or(UpdateState::Idle, UpdateState::Current),
            UpdateState::Current
        );
    }

    #[test]
    fn einstellung_standard_an() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load_settings(dir.path()).check_on_start);
        store_settings(
            dir.path(),
            Settings {
                check_on_start: false,
            },
        )
        .unwrap();
        assert!(!load_settings(dir.path()).check_on_start);
        std::fs::write(dir.path().join(SETTINGS_FILE), b"{kaputt").unwrap();
        assert!(load_settings(dir.path()).check_on_start);
    }

    #[test]
    fn info_plist_pruefen() {
        let xml = "<plist><dict>\n<key>CFBundleIdentifier</key>\n\t<string>io.example.app</string>\n<key>CFBundleShortVersionString</key><string>0.0.21</string></dict></plist>";
        assert_eq!(
            plist_value(xml, "CFBundleIdentifier"),
            Some("io.example.app")
        );
        assert_eq!(
            plist_value(xml, "CFBundleShortVersionString"),
            Some("0.0.21")
        );
        assert_eq!(plist_value(xml, "CFBundleName"), None);
        assert_eq!(
            plist_value(
                "<key>CFBundleIdentifier</key><integer>1</integer>",
                "CFBundleIdentifier"
            ),
            None
        );
    }

    #[cfg(unix)]
    #[test]
    fn bundle_tauschen_und_pruefen() {
        let root = tempfile::tempdir().unwrap();
        let mk = |dir: &Path, id: &str, ver: &str| {
            std::fs::create_dir_all(dir.join("Contents/MacOS")).unwrap();
            std::fs::write(
                dir.join("Contents/Info.plist"),
                format!("<key>CFBundleIdentifier</key><string>{id}</string><key>CFBundleShortVersionString</key><string>{ver}</string>"),
            )
            .unwrap();
            std::fs::write(dir.join("Contents/MacOS").join(BINARY), ver).unwrap();
        };
        let bundle = root.path().join("Secure Mailclient.app");
        mk(&bundle, "io.example.app", "0.0.20");
        let read = || std::fs::read_to_string(bundle.join("Contents/MacOS").join(BINARY)).unwrap();

        // Falsche Kennung oder Version: altes Bundle bleibt.
        let wrong = root.path().join("neu1/Secure Mailclient.app");
        mk(&wrong, "io.example.andere", "0.0.21");
        assert!(swap_bundle(&wrong, &bundle, "0.0.21", "io.example.app").is_err());
        let wrong = root.path().join("neu2/Secure Mailclient.app");
        mk(&wrong, "io.example.app", "0.0.22");
        assert!(swap_bundle(&wrong, &bundle, "0.0.21", "io.example.app").is_err());
        assert_eq!(read(), "0.0.20");

        let new = root.path().join("neu3/Secure Mailclient.app");
        mk(&new, "io.example.app", "0.0.21");
        swap_bundle(&new, &bundle, "0.0.21", "io.example.app").unwrap();
        assert_eq!(read(), "0.0.21");
        assert!(!root.path().join(".secure-mail-client-alt-0.0.21").exists());
    }

    #[cfg(unix)]
    #[test]
    fn datei_ersetzen() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let src = root.path().join("neu");
        let dest = root.path().join("App.AppImage");
        std::fs::write(&src, b"neu").unwrap();
        std::fs::write(&dest, b"alt").unwrap();
        replace_file(&src, &dest).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"neu");
        assert_eq!(
            std::fs::metadata(&dest).unwrap().permissions().mode() & 0o777,
            0o755
        );
        assert!(!root.path().join(".App.AppImage.neu").exists());
        // Ohne Schreibrechte: Fehler, alte Datei bleibt.
        let ro = root.path().join("ro");
        std::fs::create_dir(&ro).unwrap();
        let dest2 = ro.join("App.AppImage");
        std::fs::write(&dest2, b"alt").unwrap();
        std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o555)).unwrap();
        let denied = replace_file(&src, &dest2);
        std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o755)).unwrap();
        // Als root greifen Rechte nicht; dann gilt nur: Inhalt stimmt.
        if denied.is_err() {
            assert_eq!(std::fs::read(&dest2).unwrap(), b"alt");
        }
    }

    #[cfg(unix)]
    #[test]
    fn archiv_entpacken_in_neuen_ordner() {
        let root = tempfile::tempdir().unwrap();
        let src = root.path().join("quelle/Secure Mailclient.app/Contents");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("Info.plist"), b"x").unwrap();
        let archive = root.path().join("a.tar.gz");
        let st = Command::new(tar())
            .arg("-czf")
            .arg(&archive)
            .arg("-C")
            .arg(root.path().join("quelle"))
            .arg("Secure Mailclient.app")
            .status()
            .unwrap();
        assert!(st.success());
        let dest = root.path().join("ziel");
        std::fs::create_dir_all(dest.join("alt")).unwrap();
        extract(&archive, &dest).unwrap();
        assert!(
            dest.join("Secure Mailclient.app/Contents/Info.plist")
                .is_file()
        );
        assert!(!dest.join("alt").exists());
        // Kein Archiv: Fehler.
        assert!(extract(&root.path().join("fehlt.tar.gz"), &dest).is_err());
    }
}
