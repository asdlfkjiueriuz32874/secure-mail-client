//! Aktualisierung beim Start (Feature 28): neuesten GitHub-Release finden,
//! passende Datei laden und per SHA-256 gegen den Release-Text prüfen.
//!
//! Schutzgrenze: Release-Liste, Release-Text und Dateien kommen von außen
//! und gelten als nicht vertrauenswürdig. Übernommen wird nur, was genau dem
//! Schema der Release-Action entspricht:
//! - Tag `X.Y.Z` (nur Ziffern), höher als die laufende Version, kein Entwurf;
//! - Dateiname genau `Secure-Mailclient-<tag>-<plattform>`;
//! - Download-Adresse genau `<präfix><tag>/<dateiname>` (HTTPS, GitHub);
//! - genau eine Zeile `<64 hex>  <dateiname>` im Release-Text;
//! - Größe höchstens [`MAX_ASSET`] und genau wie angekündigt.
//!
//! Weiterleitungen nur über HTTPS zu den Hosts der Quelle. Eine Datei, deren
//! Prüfsumme nicht stimmt, wird gelöscht. Unsignierte Prototyp-Builds:
//! SHA-256 schützt vor beschädigten oder unterwegs veränderten Dateien,
//! nicht vor einem veränderten Release selbst; signierte Updates erst ab
//! Pilot (AGENTS.md Abschn. 11).

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use url::Url;

use crate::error::{Error, Result};
use crate::tls::{self, Trust};

/// Repository der Releases.
pub const REPO: &str = "asdlfkjiueriuz32874/secure-mail-client";
/// Größte zulässige Release-Datei (AppImage derzeit rund 90 MB).
pub const MAX_ASSET: u64 = 400 * 1024 * 1024;
/// Größte zulässige Antwort der Release-Liste.
const MAX_LIST: usize = 4 * 1024 * 1024;
/// Höchstens so viele Releases werden betrachtet.
const MAX_RELEASES: usize = 30;
/// Name der Beschreibung des geladenen Updates im Update-Ordner.
const STAGED_FILE: &str = "bereit.json";
const PART_FILE: &str = "download.part";
const LIST_TIMEOUT: Duration = Duration::from_secs(20);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(30 * 60);

fn err(msg: &'static str) -> Error {
    Error::Update(msg)
}

// ------------------------------------------------------------------ Version

/// Version `X.Y.Z` der Releases (nur Ziffern, ohne Zusatz).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub u64, pub u64, pub u64);

impl Version {
    pub fn parse(s: &str) -> Option<Version> {
        let mut parts = s.split('.');
        let mut next = || -> Option<u64> {
            let p = parts.next()?;
            if p.is_empty() || p.len() > 9 || !p.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            p.parse().ok()
        };
        let v = Version(next()?, next()?, next()?);
        parts.next().is_none().then_some(v)
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

// ------------------------------------------------------------------ Plattform

/// Installationsart, für die ein passendes Release-Paket existiert.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Target {
    /// macOS: `.app` aus `macos-universal.tar.gz`.
    MacUniversal,
    /// Windows: NSIS-Installationsprogramm.
    WindowsSetup,
    /// Linux: AppImage.
    LinuxAppImage,
    /// Linux: Archiv mit `install.sh` (ohne root nach `~/.local`).
    LinuxTarball,
    /// Linux: Debian-Paket (Installation braucht root).
    LinuxDeb,
}

impl Target {
    pub fn suffix(self) -> &'static str {
        match self {
            Target::MacUniversal => "macos-universal.tar.gz",
            Target::WindowsSetup => "windows-x64-setup.exe",
            Target::LinuxAppImage => "linux-x86_64.AppImage",
            Target::LinuxTarball => "linux-x86_64.tar.gz",
            Target::LinuxDeb => "linux-amd64.deb",
        }
    }

    /// Dateiname im Release für diese Version.
    pub fn asset_name(self, version: Version) -> String {
        format!("Secure-Mailclient-{version}-{}", self.suffix())
    }
}

// ------------------------------------------------------------------ Quelle

/// Woher Releases kommen. Standard: GitHub ([`Source::github`]); Tests
/// setzen eigene Adressen und eine Test-CA.
#[derive(Clone, Debug)]
pub struct Source {
    /// Adresse der Release-Liste (GitHub REST API).
    pub api: Url,
    /// Pflicht-Anfang jeder Download-Adresse, endet mit `/`.
    pub download_prefix: String,
    /// Erlaubte Hosts (auch für Weiterleitungen).
    pub hosts: Vec<String>,
    pub trust: Trust,
}

impl Source {
    pub fn github() -> Source {
        Source {
            api: Url::parse(&format!(
                "https://api.github.com/repos/{REPO}/releases?per_page={MAX_RELEASES}"
            ))
            .expect("feste Adresse"),
            download_prefix: format!("https://github.com/{REPO}/releases/download/"),
            hosts: [
                "api.github.com",
                "github.com",
                "objects.githubusercontent.com",
                "release-assets.githubusercontent.com",
            ]
            .map(str::to_owned)
            .to_vec(),
            trust: Trust::Platform,
        }
    }

    fn client(&self, timeout: Duration) -> Result<reqwest::Client> {
        let tls = tls::client_config(&self.trust)?;
        let hosts = self.hosts.clone();
        let policy = reqwest::redirect::Policy::custom(move |attempt| {
            let ok = attempt.url().scheme() == "https"
                && attempt
                    .url()
                    .host_str()
                    .is_some_and(|h| hosts.iter().any(|a| a == h));
            if attempt.previous().len() >= 5 {
                attempt.error("zu viele Weiterleitungen")
            } else if ok {
                attempt.follow()
            } else {
                attempt.stop()
            }
        });
        crate::relay::http_builder(reqwest::Client::builder())?
            .tls_backend_preconfigured((*tls).clone())
            .https_only(true)
            .redirect(policy)
            .connect_timeout(Duration::from_secs(20))
            .timeout(timeout)
            .user_agent("SecureMailclient-Update")
            .referer(false)
            .build()
            .map_err(|_| Error::Connect)
    }

    fn allowed(&self, url: &Url) -> bool {
        url.scheme() == "https"
            && url
                .host_str()
                .is_some_and(|h| self.hosts.iter().any(|a| a == h))
    }
}

// ------------------------------------------------------------------ Release

/// Gefundenes, neueres Release mit der passenden Datei.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    pub target: Target,
    pub asset: String,
    pub url: Url,
    pub size: u64,
    pub sha256: [u8; 32],
}

#[derive(Deserialize)]
struct ApiRelease {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    assets: Vec<ApiAsset>,
}

#[derive(Deserialize)]
struct ApiAsset {
    name: String,
    size: u64,
    browser_download_url: String,
}

fn hex32(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, pair) in s.as_bytes().chunks(2).enumerate() {
        let hi = (pair[0] as char).to_digit(16)?;
        let lo = (pair[1] as char).to_digit(16)?;
        out[i] = (hi * 16 + lo) as u8;
    }
    Some(out)
}

fn to_hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// SHA-256 der Datei `name` aus dem Release-Text (`sha256sum`-Format).
/// Nur genau eine passende Zeile zählt.
pub fn checksum_from_notes(notes: &str, name: &str) -> Option<[u8; 32]> {
    let mut found = None;
    for line in notes.lines() {
        let line = line.trim_end_matches('\r');
        let Some((hash, file)) = line.split_once("  ") else {
            continue;
        };
        if file != name {
            continue;
        }
        if found.is_some() {
            return None;
        }
        found = Some(hex32(&hash.to_ascii_lowercase())?);
    }
    found
}

/// Wählt aus der Release-Liste das höchste gültige Release über `current`.
pub fn select(
    list: &[u8],
    source: &Source,
    current: Version,
    target: Target,
) -> Result<Option<Release>> {
    let releases: Vec<ApiRelease> =
        serde_json::from_slice(list).map_err(|_| err("Release-Liste ist ungültig"))?;
    let mut candidates: Vec<(Version, ApiRelease)> = releases
        .into_iter()
        .take(MAX_RELEASES)
        .filter(|r| !r.draft)
        .filter_map(|r| Some((Version::parse(&r.tag_name)?, r)))
        .filter(|(v, _)| *v > current)
        .collect();
    candidates.sort_by_key(|c| std::cmp::Reverse(c.0));
    for (version, r) in candidates {
        let name = target.asset_name(version);
        let Some(asset) = r.assets.iter().find(|a| a.name == name) else {
            continue;
        };
        let expected = format!("{}{}/{}", source.download_prefix, r.tag_name, name);
        let Ok(url) = Url::parse(&asset.browser_download_url) else {
            continue;
        };
        if asset.browser_download_url != expected || !source.allowed(&url) {
            continue;
        }
        if asset.size == 0 || asset.size > MAX_ASSET {
            continue;
        }
        let Some(sha256) = r
            .body
            .as_deref()
            .and_then(|b| checksum_from_notes(b, &name))
        else {
            continue;
        };
        return Ok(Some(Release {
            version,
            target,
            asset: name,
            url,
            size: asset.size,
            sha256,
        }));
    }
    Ok(None)
}

fn classify(e: reqwest::Error) -> Error {
    crate::dav::client::classify(e)
}

/// Fragt die Release-Liste ab und liefert ein neueres Release, falls es
/// eines mit passender Datei und Prüfsumme gibt.
pub async fn check(source: &Source, current: Version, target: Target) -> Result<Option<Release>> {
    let client = source.client(LIST_TIMEOUT)?;
    let mut resp = client
        .get(source.api.clone())
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .send()
        .await
        .map_err(classify)?;
    if !resp.status().is_success() {
        return Err(err("Die Release-Liste ist nicht abrufbar"));
    }
    if resp.content_length().is_some_and(|n| n > MAX_LIST as u64) {
        return Err(err("Release-Liste ist zu groß"));
    }
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(classify)? {
        if body.len() + chunk.len() > MAX_LIST {
            return Err(err("Release-Liste ist zu groß"));
        }
        body.extend_from_slice(&chunk);
    }
    select(&body, source, current, target)
}

// ------------------------------------------------------------------ Laden

/// Beschreibung eines geladenen und geprüften Updates (`bereit.json`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Staged {
    pub version: String,
    pub target: Target,
    pub file: String,
    pub sha256: String,
    /// Installation ist fehlgeschlagen (Grund); dann nicht erneut versuchen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<String>,
}

impl Staged {
    pub fn version(&self) -> Option<Version> {
        Version::parse(&self.version)
    }
}

fn write_atomic(dir: &Path, name: &str, data: &[u8]) -> std::io::Result<()> {
    let tmp = dir.join(format!("{name}.tmp"));
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, dir.join(name))
}

/// Lädt die Datei des Releases nach `dir` (wird vorher geleert), prüft
/// Größe und SHA-256 und legt `bereit.json` ab.
pub async fn download(source: &Source, release: &Release, dir: &Path) -> Result<Staged> {
    if !source.allowed(&release.url) {
        return Err(err("Download-Adresse ist nicht erlaubt"));
    }
    clear(dir);
    std::fs::create_dir_all(dir).map_err(|_| err("Update-Ordner ist nicht beschreibbar"))?;
    let part = dir.join(PART_FILE);
    let result = fetch_to(source, release, &part).await;
    if let Err(e) = result {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    std::fs::rename(&part, dir.join(&release.asset))
        .map_err(|_| err("Update-Ordner ist nicht beschreibbar"))?;
    let staged = Staged {
        version: release.version.to_string(),
        target: release.target,
        file: release.asset.clone(),
        sha256: to_hex(&release.sha256),
        failed: None,
    };
    let data = serde_json::to_vec_pretty(&staged).map_err(|_| err("interner Fehler"))?;
    write_atomic(dir, STAGED_FILE, &data)
        .map_err(|_| err("Update-Ordner ist nicht beschreibbar"))?;
    Ok(staged)
}

async fn fetch_to(source: &Source, release: &Release, part: &Path) -> Result<()> {
    let client = source.client(DOWNLOAD_TIMEOUT)?;
    let mut resp = client
        .get(release.url.clone())
        .header("Accept", "application/octet-stream")
        .send()
        .await
        .map_err(classify)?;
    if !resp.status().is_success() || !source.allowed(resp.url()) {
        return Err(err("Die Datei ist nicht abrufbar"));
    }
    if resp.content_length().is_some_and(|n| n != release.size) {
        return Err(err("Die Datei hat nicht die angekündigte Größe"));
    }
    let mut file =
        std::fs::File::create(part).map_err(|_| err("Update-Ordner ist nicht beschreibbar"))?;
    let mut hasher = Sha256::new();
    let mut len: u64 = 0;
    while let Some(chunk) = resp.chunk().await.map_err(classify)? {
        len += chunk.len() as u64;
        if len > release.size {
            return Err(err("Die Datei hat nicht die angekündigte Größe"));
        }
        hasher.update(&chunk);
        file.write_all(&chunk)
            .map_err(|_| err("Update-Ordner ist nicht beschreibbar"))?;
    }
    if len != release.size {
        return Err(err("Die Datei hat nicht die angekündigte Größe"));
    }
    file.sync_all()
        .map_err(|_| err("Update-Ordner ist nicht beschreibbar"))?;
    if hasher.finalize().as_slice() != release.sha256 {
        return Err(err("Die Prüfsumme der Datei stimmt nicht"));
    }
    Ok(())
}

/// Liest `bereit.json`. Nur gültige Angaben zählen: Version, Dateiname
/// genau nach Schema (kein Pfad), Prüfsumme hex.
pub fn staged(dir: &Path) -> Option<Staged> {
    let data = std::fs::read(dir.join(STAGED_FILE)).ok()?;
    if data.len() > 4096 {
        return None;
    }
    let s: Staged = serde_json::from_slice(&data).ok()?;
    let v = s.version()?;
    (s.file == s.target.asset_name(v) && hex32(&s.sha256).is_some()).then_some(s)
}

/// Merkt sich, dass die Installation fehlgeschlagen ist.
pub fn mark_failed(dir: &Path, staged: &Staged, reason: &str) {
    let mut s = staged.clone();
    s.failed = Some(reason.chars().take(200).collect());
    if let Ok(data) = serde_json::to_vec_pretty(&s) {
        let _ = write_atomic(dir, STAGED_FILE, &data);
    }
}

/// Prüft die geladene Datei erneut (SHA-256) und liefert ihren Pfad.
pub fn verify(dir: &Path, staged: &Staged) -> Result<PathBuf> {
    let expected = hex32(&staged.sha256).ok_or(err("Prüfsumme fehlt"))?;
    let path = dir.join(&staged.file);
    let mut f = std::fs::File::open(&path).map_err(|_| err("Die Datei fehlt"))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut len: u64 = 0;
    loop {
        let n = f
            .read(&mut buf)
            .map_err(|_| err("Die Datei ist nicht lesbar"))?;
        if n == 0 {
            break;
        }
        len += n as u64;
        if len > MAX_ASSET {
            return Err(err("Die Datei ist zu groß"));
        }
        hasher.update(&buf[..n]);
    }
    if hasher.finalize().as_slice() != expected {
        return Err(err("Die Prüfsumme der Datei stimmt nicht"));
    }
    Ok(path)
}

/// Löscht den Update-Ordner samt Inhalt.
pub fn clear(dir: &Path) {
    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notes(lines: &[&str]) -> String {
        format!("Unsigniert.\n\nSHA-256:\n```\n{}\n```\n", lines.join("\n"))
    }

    const H1: &str = "e71e25da4047493256694eeb9978ab9d370c81ffd22068491ee22cc001e0c9f1";
    const H2: &str = "0167956161e6314a7e81d9c85d6e3d6a842457afdf3d0f340800c97c2a9f83a6";

    #[test]
    fn versionen() {
        assert_eq!(Version::parse("0.0.19"), Some(Version(0, 0, 19)));
        assert!(Version::parse("1.2.10").unwrap() > Version::parse("1.2.9").unwrap());
        assert!(Version::parse("0.1.0").unwrap() > Version::parse("0.0.99").unwrap());
        for bad in [
            "",
            "1.2",
            "1.2.3.4",
            "v1.2.3",
            "1.2.3-1",
            "1..3",
            "1.2.x",
            "1234567890.0.0",
            " 1.2.3",
        ] {
            assert_eq!(Version::parse(bad), None, "{bad}");
        }
        assert_eq!(Version(1, 2, 3).to_string(), "1.2.3");
    }

    #[test]
    fn pruefsumme_aus_dem_release_text() {
        let name = "Secure-Mailclient-0.0.19-linux-amd64.deb";
        let n = notes(&[
            &format!("{H1}  {name}"),
            &format!("{H2}  Secure-Mailclient-0.0.19-linux-x86_64.AppImage"),
        ]);
        assert_eq!(checksum_from_notes(&n, name), hex32(H1));
        // Windows-Zeilenenden, Großbuchstaben.
        let n = format!("{}  {name}\r\n", H1.to_uppercase());
        assert_eq!(checksum_from_notes(&n, name), hex32(H1));
        // Fehlt, doppelt, kaputt, nur Präfix des Namens.
        assert_eq!(checksum_from_notes(&notes(&[]), name), None);
        assert_eq!(
            checksum_from_notes(
                &notes(&[&format!("{H1}  {name}"), &format!("{H2}  {name}")]),
                name
            ),
            None
        );
        assert_eq!(
            checksum_from_notes(&format!("{}  {name}", &H1[..63]), name),
            None
        );
        assert_eq!(
            checksum_from_notes(&format!("{}zz  {name}", &H1[..62]), name),
            None
        );
        assert_eq!(
            checksum_from_notes(&format!("{H1}  {name}.alt"), name),
            None
        );
        assert_eq!(checksum_from_notes(&format!("{H1} {name}"), name), None);
    }

    fn source() -> Source {
        Source::github()
    }

    fn release_json(
        tag: &str,
        draft: bool,
        assets: &[(&str, u64, &str)],
        body: &str,
    ) -> serde_json::Value {
        serde_json::json!({
            "tag_name": tag,
            "draft": draft,
            "prerelease": true,
            "body": body,
            "assets": assets.iter().map(|(n, s, u)| serde_json::json!({
                "name": n, "size": s, "browser_download_url": u
            })).collect::<Vec<_>>(),
        })
    }

    fn url(tag: &str, name: &str) -> String {
        format!("https://github.com/{REPO}/releases/download/{tag}/{name}")
    }

    #[test]
    fn neuestes_gueltiges_release() {
        let t = Target::LinuxDeb;
        let n20 = t.asset_name(Version(0, 0, 20));
        let n21 = t.asset_name(Version(0, 0, 21));
        let n19 = t.asset_name(Version(0, 0, 19));
        let list = serde_json::json!([
            // Höchste Version, aber Entwurf.
            release_json(
                "0.0.22",
                true,
                &[(
                    &t.asset_name(Version(0, 0, 22)),
                    10,
                    &url("0.0.22", &t.asset_name(Version(0, 0, 22)))
                )],
                &notes(&[&format!("{H1}  {}", t.asset_name(Version(0, 0, 22)))])
            ),
            // Ohne Prüfsumme im Text.
            release_json(
                "0.0.21",
                false,
                &[(&n21, 10, &url("0.0.21", &n21))],
                "keine Prüfsummen"
            ),
            release_json(
                "0.0.20",
                false,
                &[(&n20, 10, &url("0.0.20", &n20))],
                &notes(&[&format!("{H2}  {n20}")])
            ),
            release_json(
                "0.0.19",
                false,
                &[(&n19, 10, &url("0.0.19", &n19))],
                &notes(&[&format!("{H1}  {n19}")])
            ),
            release_json("v9.9.9", false, &[], ""),
        ]);
        let data = serde_json::to_vec(&list).unwrap();
        let r = select(&data, &source(), Version(0, 0, 19), t)
            .unwrap()
            .unwrap();
        assert_eq!(r.version, Version(0, 0, 20));
        assert_eq!(r.asset, n20);
        assert_eq!(r.sha256, hex32(H2).unwrap());
        assert_eq!(r.url.as_str(), url("0.0.20", &n20));
        // Gleiche oder neuere laufende Version: nichts.
        assert_eq!(
            select(&data, &source(), Version(0, 0, 20), t).unwrap(),
            None
        );
        assert_eq!(select(&data, &source(), Version(1, 0, 0), t).unwrap(), None);
        // Andere Plattform ohne Datei: nichts.
        assert_eq!(
            select(&data, &source(), Version(0, 0, 1), Target::WindowsSetup).unwrap(),
            None
        );
        assert!(select(b"{kein json", &source(), Version(0, 0, 1), t).is_err());
    }

    #[test]
    fn fremde_adressen_und_groessen_werden_verworfen() {
        let t = Target::MacUniversal;
        let name = t.asset_name(Version(0, 0, 30));
        let body = notes(&[&format!("{H1}  {name}")]);
        let bad_urls = [
            format!("https://example.org/{REPO}/releases/download/0.0.30/{name}"),
            format!("http://github.com/{REPO}/releases/download/0.0.30/{name}"),
            format!("https://github.com/andere/repo/releases/download/0.0.30/{name}"),
            format!("https://github.com/{REPO}/releases/download/0.0.31/{name}"),
            format!("https://github.com/{REPO}/releases/download/0.0.30/../x/{name}"),
            "kein url".to_owned(),
        ];
        for u in &bad_urls {
            let list = serde_json::json!([release_json("0.0.30", false, &[(&name, 10, u)], &body)]);
            let data = serde_json::to_vec(&list).unwrap();
            assert_eq!(
                select(&data, &source(), Version(0, 0, 1), t).unwrap(),
                None,
                "{u}"
            );
        }
        for size in [0, MAX_ASSET + 1] {
            let list = serde_json::json!([release_json(
                "0.0.30",
                false,
                &[(&name, size, &url("0.0.30", &name))],
                &body
            )]);
            let data = serde_json::to_vec(&list).unwrap();
            assert_eq!(
                select(&data, &source(), Version(0, 0, 1), t).unwrap(),
                None,
                "{size}"
            );
        }
    }

    #[test]
    fn bereit_json_nur_nach_schema() {
        let dir = tempfile::tempdir().unwrap();
        let ok = Staged {
            version: "0.0.20".into(),
            target: Target::LinuxAppImage,
            file: Target::LinuxAppImage.asset_name(Version(0, 0, 20)),
            sha256: H1.into(),
            failed: None,
        };
        std::fs::write(
            dir.path().join(STAGED_FILE),
            serde_json::to_vec(&ok).unwrap(),
        )
        .unwrap();
        assert_eq!(staged(dir.path()), Some(ok.clone()));
        for bad in [
            Staged {
                file: "../../bin/sh".into(),
                ..ok.clone()
            },
            Staged {
                file: Target::LinuxDeb.asset_name(Version(0, 0, 20)),
                ..ok.clone()
            },
            Staged {
                version: "0.0.20-1".into(),
                ..ok.clone()
            },
            Staged {
                sha256: "xyz".into(),
                ..ok.clone()
            },
        ] {
            std::fs::write(
                dir.path().join(STAGED_FILE),
                serde_json::to_vec(&bad).unwrap(),
            )
            .unwrap();
            assert_eq!(staged(dir.path()), None, "{bad:?}");
        }
        mark_failed(dir.path(), &ok, "keine Schreibrechte");
        assert_eq!(
            staged(dir.path()).unwrap().failed.as_deref(),
            Some("keine Schreibrechte")
        );
    }

    #[test]
    fn erneute_pruefung_der_datei() {
        let dir = tempfile::tempdir().unwrap();
        let data = b"Inhalt des Pakets";
        let t = Target::LinuxTarball;
        let file = t.asset_name(Version(0, 0, 20));
        std::fs::write(dir.path().join(&file), data).unwrap();
        let s = Staged {
            version: "0.0.20".into(),
            target: t,
            file: file.clone(),
            sha256: to_hex(&Sha256::digest(data)),
            failed: None,
        };
        assert_eq!(verify(dir.path(), &s).unwrap(), dir.path().join(&file));
        std::fs::write(dir.path().join(&file), b"veraendert").unwrap();
        assert!(verify(dir.path(), &s).is_err());
        std::fs::remove_file(dir.path().join(&file)).unwrap();
        assert!(verify(dir.path(), &s).is_err());
    }
}
