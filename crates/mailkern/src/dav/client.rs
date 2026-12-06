//! HTTP-Zugang zu CalDAV (RFC 4791) und CardDAV (RFC 6352).
//!
//! - Nur HTTPS, TLS-Profil wie bei IMAP/SMTP (`tls::client_config`).
//! - Weiterleitungen werden selbst behandelt: nur auf dieselbe Origin
//!   (Schema, Host, Port). Jede andere Umleitung bricht ab, bevor eine
//!   Anfrage mit Zugangsdaten gesendet wird. Pfade aus Serverantworten
//!   gelten ebenso nur innerhalb der Origin.
//! - Antwortgrößen und Zeit sind begrenzt.

use std::time::Duration;

use reqwest::{Method, StatusCode};
use url::Url;
use zeroize::Zeroizing;

use super::xml::{self, CALDAV, CARDDAV, CS, DAV, ICAL};
use crate::error::{Error, Result};
use crate::tls::{self, Trust};

const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_BODY: usize = 16 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;
/// Höchstzahl Einträge je Sammlung.
pub const MAX_ITEMS: usize = 10_000;

/// Art einer Sammlung.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CollectionKind {
    Calendar,
    Addressbook,
}

impl CollectionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            CollectionKind::Calendar => "calendar",
            CollectionKind::Addressbook => "addressbook",
        }
    }
    pub fn parse(s: &str) -> Option<CollectionKind> {
        match s {
            "calendar" => Some(CollectionKind::Calendar),
            "addressbook" => Some(CollectionKind::Addressbook),
            _ => None,
        }
    }
    fn content_type(self) -> &'static str {
        match self {
            CollectionKind::Calendar => "text/calendar; charset=utf-8",
            CollectionKind::Addressbook => "text/vcard; charset=utf-8",
        }
    }
}

/// Gefundene Sammlung.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub kind: CollectionKind,
    /// Pfad (immer mit `/` am Ende).
    pub href: String,
    pub name: String,
    pub color: Option<String>,
}

/// Prüft die Server-Adresse eines DAV-Kontos (Nutzereingabe). Ohne Schema
/// wird `https://` angenommen; `http://` wird abgewiesen.
pub fn parse_base(input: &str) -> Result<Url> {
    let input = input.trim();
    if input.is_empty() || input.len() > 2000 || input.chars().any(char::is_control) {
        return Err(Error::InvalidInput("Server-Adresse ist ungültig"));
    }
    let with = if input.contains("://") {
        input.to_owned()
    } else {
        format!("https://{input}")
    };
    let mut u =
        Url::parse(&with).map_err(|_| Error::InvalidInput("Server-Adresse ist ungültig"))?;
    if u.scheme() != "https" {
        return Err(Error::InvalidInput(
            "Nur verschlüsselte Verbindungen (https://) sind erlaubt",
        ));
    }
    if u.host_str().is_none_or(str::is_empty) || !u.username().is_empty() || u.password().is_some()
    {
        return Err(Error::InvalidInput("Server-Adresse ist ungültig"));
    }
    u.set_query(None);
    u.set_fragment(None);
    if !u.path().ends_with('/') {
        let p = format!("{}/", u.path());
        u.set_path(&p);
    }
    Ok(u)
}

/// Origin als Text (für den Schlüssel der Zugangsdaten).
pub fn origin(u: &Url) -> String {
    u.origin().ascii_serialization()
}

/// Antwort einer Anfrage.
pub struct Resp {
    pub status: u16,
    pub etag: Option<String>,
    pub body: Vec<u8>,
}

pub struct DavClient {
    http: reqwest::Client,
    base: Url,
    username: String,
    password: Zeroizing<String>,
    /// Digest-Zustand (Nonce, Zähler), sobald der Server Digest verlangt
    /// (RFC 7616; z. B. all-inkl für CalDAV, Issue #96). Danach wird nur
    /// noch Digest gesendet, kein Basic mehr.
    digest: std::sync::Mutex<Option<http_auth::digest::DigestClient>>,
}

/// Höchstzahl neuer Digest-Aufforderungen je Anfrage (erste Aufforderung,
/// abgelaufene Nonce).
const MAX_DIGEST_RETRIES: u32 = 2;

impl DavClient {
    pub fn new(
        trust: &Trust,
        base: Url,
        username: &str,
        password: Zeroizing<String>,
    ) -> Result<DavClient> {
        let tls = tls::client_config(trust)?;
        let http = crate::relay::http_builder(reqwest::Client::builder())?
            .tls_backend_preconfigured((*tls).clone())
            .https_only(true)
            // Weiterleitungen nur selbst und nur innerhalb der Origin.
            .redirect(reqwest::redirect::Policy::none())
            .timeout(TIMEOUT)
            .user_agent("SecureMailclient")
            .build()
            .map_err(|_| Error::Tls)?;
        Ok(DavClient {
            http,
            base,
            username: username.to_owned(),
            password,
            digest: std::sync::Mutex::new(None),
        })
    }

    /// `Authorization` für Digest, falls der Server Digest verlangt hat.
    fn digest_header(&self, method: &str, url: &Url, body: &[u8]) -> Result<Option<String>> {
        let mut guard = self.digest.lock().unwrap_or_else(|e| e.into_inner());
        let Some(d) = guard.as_mut() else {
            return Ok(None);
        };
        let uri = match url.query() {
            Some(q) => format!("{}?{q}", url.path()),
            None => url.path().to_owned(),
        };
        d.respond(&http_auth::PasswordParams {
            username: &self.username,
            password: &self.password,
            uri: &uri,
            method,
            body: Some(body),
        })
        .map(Some)
        .map_err(|_| Error::Protocol)
    }

    /// Wertet eine 401 aus: Bietet der Server Digest an, wird der Zustand
    /// übernommen und `true` zurückgegeben (Anfrage wiederholen). Hatten
    /// wir schon Digest, nur bei abgelaufener Nonce (`stale=true`); sonst
    /// sind die Zugangsdaten falsch.
    fn accept_digest(&self, headers: &reqwest::header::HeaderMap) -> bool {
        let mut guard = self.digest.lock().unwrap_or_else(|e| e.into_inner());
        let had = guard.is_some();
        for v in headers.get_all(reqwest::header::WWW_AUTHENTICATE) {
            let Ok(v) = v.to_str() else { continue };
            let Ok(challenges) = http_auth::parse_challenges(v) else {
                continue;
            };
            for c in &challenges {
                let Ok(d) = http_auth::digest::DigestClient::try_from(c) else {
                    continue;
                };
                if had && !d.stale() {
                    return false;
                }
                *guard = Some(d);
                return true;
            }
        }
        false
    }

    pub fn base(&self) -> &Url {
        &self.base
    }

    /// Pfad aus einer Serverantwort auflösen; nur dieselbe Origin.
    pub fn resolve(&self, href: &str) -> Result<Url> {
        let u = self.base.join(href.trim()).map_err(|_| Error::Protocol)?;
        if u.origin() != self.base.origin() {
            return Err(Error::DavRedirect);
        }
        Ok(u)
    }

    /// Pfad einer URL (für die Ablage).
    pub fn path_of(u: &Url) -> String {
        u.path().to_owned()
    }

    async fn send(
        &self,
        method: &str,
        url: Url,
        depth: Option<&str>,
        headers: &[(&str, String)],
        body: Option<(String, &str)>,
    ) -> Result<Resp> {
        let method = Method::from_bytes(method.as_bytes()).map_err(|_| Error::Protocol)?;
        let mut url = url;
        let mut redirects = 0;
        let mut digest_retries = 0;
        loop {
            if url.origin() != self.base.origin() {
                return Err(Error::DavRedirect);
            }
            let body_bytes = body.as_ref().map(|(b, _)| b.as_bytes()).unwrap_or(&[]);
            let mut req = self.http.request(method.clone(), url.clone());
            req = match self.digest_header(method.as_str(), &url, body_bytes)? {
                Some(h) => req.header(reqwest::header::AUTHORIZATION, h),
                None => req.basic_auth(&self.username, Some(self.password.as_str())),
            };
            if let Some(d) = depth {
                req = req.header("Depth", d);
            }
            for (k, v) in headers {
                req = req.header(*k, v);
            }
            if let Some((b, ct)) = &body {
                req = req.header("Content-Type", *ct).body(b.clone());
            }
            let mut resp = req.send().await.map_err(classify)?;
            let status = resp.status();
            if status.is_redirection() && status != StatusCode::NOT_MODIFIED {
                let loc = resp
                    .headers()
                    .get("location")
                    .and_then(|v| v.to_str().ok())
                    .ok_or(Error::Protocol)?;
                let next = url.join(loc).map_err(|_| Error::Protocol)?;
                if next.origin() != self.base.origin() {
                    return Err(Error::DavRedirect);
                }
                redirects += 1;
                if redirects > MAX_REDIRECTS {
                    return Err(Error::DavRedirect);
                }
                url = next;
                continue;
            }
            if status == StatusCode::UNAUTHORIZED
                && digest_retries < MAX_DIGEST_RETRIES
                && self.accept_digest(resp.headers())
            {
                // Gleiche Anfrage mit Digest wiederholen (nur dieselbe Origin).
                digest_retries += 1;
                continue;
            }
            if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
                return Err(Error::LoginRejected);
            }
            let etag = resp
                .headers()
                .get("etag")
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned);
            let mut out = Vec::new();
            while let Some(chunk) = resp.chunk().await.map_err(classify)? {
                if out.len() + chunk.len() > MAX_BODY {
                    return Err(Error::MessageTooLarge);
                }
                out.extend_from_slice(&chunk);
            }
            return Ok(Resp {
                status: status.as_u16(),
                etag,
                body: out,
            });
        }
    }

    async fn propfind(
        &self,
        url: Url,
        depth: &str,
        props: &[(&str, &str)],
    ) -> Result<Vec<xml::Response>> {
        let body = xml::propfind(props);
        let r = self
            .send(
                "PROPFIND",
                url,
                Some(depth),
                &[],
                Some((body, "application/xml; charset=utf-8")),
            )
            .await?;
        if r.status != 207 {
            return Err(Error::DavStatus(r.status));
        }
        xml::multistatus(&r.body)
    }

    /// Findet Kalender und Adressbücher (RFC 6764: `/.well-known`, Principal,
    /// Home-Sets).
    pub async fn discover(&self) -> Result<Vec<Found>> {
        let origin = self.resolve("/")?;
        let mut candidates = vec![self.base.clone()];
        for w in ["/.well-known/caldav", "/.well-known/carddav"] {
            candidates.push(origin.join(w).map_err(|_| Error::Protocol)?);
        }
        let mut principals: Vec<Url> = Vec::new();
        for c in candidates {
            match self
                .propfind(c, "0", &[(DAV, "current-user-principal")])
                .await
            {
                Ok(rs) => {
                    for r in rs {
                        if let Some(h) = r
                            .prop(DAV, "current-user-principal")
                            .and_then(|p| p.hrefs.first())
                        {
                            let u = self.resolve(h)?;
                            if !principals.contains(&u) {
                                principals.push(u);
                            }
                        }
                    }
                }
                Err(e) if fatal(&e) => return Err(e),
                Err(_) => {}
            }
            if !principals.is_empty() {
                break;
            }
        }
        let mut homes: Vec<Url> = Vec::new();
        for p in &principals {
            let rs = self
                .propfind(
                    p.clone(),
                    "0",
                    &[
                        (CALDAV, "calendar-home-set"),
                        (CARDDAV, "addressbook-home-set"),
                    ],
                )
                .await?;
            for r in rs {
                for (ns, local) in [
                    (CALDAV, "calendar-home-set"),
                    (CARDDAV, "addressbook-home-set"),
                ] {
                    for h in r
                        .prop(ns, local)
                        .map(|p| p.hrefs.clone())
                        .unwrap_or_default()
                    {
                        let u = self.resolve(&h)?;
                        if !homes.contains(&u) {
                            homes.push(u);
                        }
                    }
                }
            }
        }
        // Ohne Principal: Adresse selbst als Home oder Sammlung versuchen.
        if homes.is_empty() {
            homes.push(self.base.clone());
        }
        let mut found: Vec<Found> = Vec::new();
        for h in homes {
            let rs = match self
                .propfind(
                    h,
                    "1",
                    &[
                        (DAV, "resourcetype"),
                        (DAV, "displayname"),
                        (ICAL, "calendar-color"),
                        (CALDAV, "supported-calendar-component-set"),
                    ],
                )
                .await
            {
                Ok(rs) => rs,
                Err(e) if fatal(&e) => return Err(e),
                Err(_) => continue,
            };
            for r in rs {
                let kind = if r.has_type(CALDAV, "calendar") {
                    // Nur Kalender mit Terminen (keine reinen Aufgabenlisten).
                    let comps = r
                        .prop(CALDAV, "supported-calendar-component-set")
                        .map(|p| p.comps.clone())
                        .unwrap_or_default();
                    if !comps.is_empty() && !comps.iter().any(|c| c.eq_ignore_ascii_case("VEVENT"))
                    {
                        continue;
                    }
                    CollectionKind::Calendar
                } else if r.has_type(CARDDAV, "addressbook") {
                    CollectionKind::Addressbook
                } else {
                    continue;
                };
                let mut u = self.resolve(&r.href)?;
                if !u.path().ends_with('/') {
                    let p = format!("{}/", u.path());
                    u.set_path(&p);
                }
                let href = Self::path_of(&u);
                if found.iter().any(|f| f.href == href) {
                    continue;
                }
                let name = r
                    .text(DAV, "displayname")
                    .map(|n| super::ical::clean_text(&n).chars().take(100).collect())
                    .filter(|n: &String| !n.is_empty())
                    .unwrap_or_else(|| match kind {
                        CollectionKind::Calendar => "Kalender".to_owned(),
                        CollectionKind::Addressbook => "Adressbuch".to_owned(),
                    });
                let color = r.text(ICAL, "calendar-color").and_then(|c| clean_color(&c));
                found.push(Found {
                    kind,
                    href,
                    name,
                    color,
                });
            }
        }
        if found.is_empty() {
            return Err(Error::DavNothingFound);
        }
        Ok(found)
    }

    /// Kennung des Sammlungsstands (`getctag`), falls angeboten.
    pub async fn ctag(&self, href: &str) -> Result<Option<String>> {
        Ok(self.state(href).await?.0)
    }

    /// Stand der Sammlung: `getctag` und `sync-token` (RFC 6578), falls
    /// angeboten.
    pub async fn state(&self, href: &str) -> Result<(Option<String>, Option<String>)> {
        let rs = self
            .propfind(
                self.resolve(href)?,
                "0",
                &[(CS, "getctag"), (DAV, "sync-token")],
            )
            .await?;
        let r = rs.first();
        Ok((
            r.and_then(|r| r.text(CS, "getctag")),
            r.and_then(|r| r.text(DAV, "sync-token")),
        ))
    }

    /// Änderungen seit `token` (`sync-collection`, RFC 6578): geänderte
    /// Einträge mit ETag, entfernte Einträge und neuer Token. Lehnt der
    /// Server ab (z. B. Token ungültig), Fehler: Der Aufrufer gleicht dann
    /// vollständig ab.
    pub async fn sync_changes(&self, href: &str, token: &str) -> Result<SyncChanges> {
        let coll = self.resolve(href)?;
        let r = self
            .send(
                "REPORT",
                coll.clone(),
                Some("0"),
                &[],
                Some((
                    xml::sync_collection(token),
                    "application/xml; charset=utf-8",
                )),
            )
            .await
            // 403 heißt hier „Token ungültig“ (RFC 6578 Abschn. 3.2,
            // DAV:valid-sync-token); die Anmeldung hat der Aufrufer gerade
            // mit derselben Sammlung geprüft. Kein Anmeldefehler, sondern
            // Rückfall auf den vollständigen Abgleich.
            .map_err(|e| match e {
                Error::LoginRejected => Error::DavStatus(403),
                other => other,
            })?;
        if r.status != 207 {
            return Err(Error::DavStatus(r.status));
        }
        let token = xml::sync_token(&r.body)?.ok_or(Error::Unparsable)?;
        let mut out = SyncChanges {
            token,
            ..Default::default()
        };
        for resp in xml::multistatus(&r.body)? {
            let Ok(u) = self.resolve(&resp.href) else {
                continue;
            };
            if u.path() == coll.path() || !u.path().starts_with(coll.path()) {
                continue;
            }
            let path = Self::path_of(&u);
            if matches!(resp.status, Some(404) | Some(410)) {
                out.removed.push(path);
            } else if let Some(e) = resp.text(DAV, "getetag") {
                out.changed.push((path, e));
            }
            if out.changed.len() + out.removed.len() > MAX_ITEMS {
                return Err(Error::MessageTooLarge);
            }
        }
        Ok(out)
    }

    /// Alle Einträge einer Sammlung mit ETag (Pfad, ETag).
    pub async fn etags(&self, href: &str) -> Result<Vec<(String, String)>> {
        let coll = self.resolve(href)?;
        let rs = self
            .propfind(
                coll.clone(),
                "1",
                &[(DAV, "getetag"), (DAV, "resourcetype")],
            )
            .await?;
        let mut out = Vec::new();
        for r in rs {
            if r.has_type(DAV, "collection") {
                continue;
            }
            let Ok(u) = self.resolve(&r.href) else {
                continue;
            };
            // Nur direkte Einträge dieser Sammlung.
            if u.path() == coll.path() || !u.path().starts_with(coll.path()) {
                continue;
            }
            if let Some(e) = r.text(DAV, "getetag") {
                out.push((Self::path_of(&u), e));
            }
            if out.len() > MAX_ITEMS {
                return Err(Error::MessageTooLarge);
            }
        }
        Ok(out)
    }

    /// Lädt Einträge (Pfad, ETag, Daten) per Multiget.
    pub async fn multiget(
        &self,
        kind: CollectionKind,
        href: &str,
        items: &[String],
    ) -> Result<Vec<(String, Option<String>, String)>> {
        let coll = self.resolve(href)?;
        let body = xml::multiget(kind == CollectionKind::Calendar, items);
        let r = self
            .send(
                "REPORT",
                coll,
                Some("1"),
                &[],
                Some((body, "application/xml; charset=utf-8")),
            )
            .await?;
        if r.status != 207 {
            return Err(Error::DavStatus(r.status));
        }
        let (ns, local) = match kind {
            CollectionKind::Calendar => (CALDAV, "calendar-data"),
            CollectionKind::Addressbook => (CARDDAV, "address-data"),
        };
        let mut out = Vec::new();
        for resp in xml::multistatus(&r.body)? {
            let Ok(u) = self.resolve(&resp.href) else {
                continue;
            };
            let Some(data) = resp.prop(ns, local).map(|p| p.text.clone()) else {
                continue;
            };
            if data.len() > super::ical::MAX_OBJECT {
                continue;
            }
            out.push((Self::path_of(&u), resp.text(DAV, "getetag"), data));
        }
        Ok(out)
    }

    /// Lädt einen Eintrag. `None` bei 404.
    pub async fn get(&self, href: &str) -> Result<Option<(String, Option<String>)>> {
        let r = self
            .send("GET", self.resolve(href)?, None, &[], None)
            .await?;
        match r.status {
            404 | 410 => Ok(None),
            200 => {
                if r.body.len() > super::ical::MAX_OBJECT {
                    return Err(Error::MessageTooLarge);
                }
                let text = String::from_utf8(r.body).map_err(|_| Error::Unparsable)?;
                Ok(Some((text, r.etag)))
            }
            s => Err(Error::DavStatus(s)),
        }
    }

    /// Schreibt einen Eintrag. Neu (`etag = None`): `If-None-Match: *`;
    /// sonst `If-Match`. 412 → [`Error::DavConflict`]. Gibt das neue ETag
    /// zurück, falls der Server es mitteilt.
    pub async fn put(
        &self,
        kind: CollectionKind,
        href: &str,
        data: &str,
        etag: Option<&str>,
    ) -> Result<Option<String>> {
        let header = match etag {
            Some(e) => ("If-Match", e.to_owned()),
            None => ("If-None-Match", "*".to_owned()),
        };
        let r = self
            .send(
                "PUT",
                self.resolve(href)?,
                None,
                &[header],
                Some((data.to_owned(), kind.content_type())),
            )
            .await?;
        match r.status {
            200 | 201 | 204 => Ok(r.etag.filter(|e| !e.starts_with("W/"))),
            412 => Err(Error::DavConflict),
            s => Err(Error::DavStatus(s)),
        }
    }

    /// Löscht einen Eintrag mit `If-Match`. Bereits gelöscht (404) gilt als Erfolg.
    pub async fn delete(&self, href: &str, etag: Option<&str>) -> Result<()> {
        let headers: Vec<(&str, String)> = etag
            .map(|e| ("If-Match", e.to_owned()))
            .into_iter()
            .collect();
        let r = self
            .send("DELETE", self.resolve(href)?, None, &headers, None)
            .await?;
        match r.status {
            200 | 202 | 204 | 404 | 410 => Ok(()),
            412 => Err(Error::DavConflict),
            s => Err(Error::DavStatus(s)),
        }
    }
}

/// Fehler, bei denen die Suche nicht mit der nächsten Adresse weitermacht.
/// Ergebnis von [`DavClient::sync_changes`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SyncChanges {
    pub token: String,
    /// Geänderte oder neue Einträge (Pfad, ETag).
    pub changed: Vec<(String, String)>,
    /// Entfernte Einträge (Pfad).
    pub removed: Vec<String>,
}

pub fn fatal(e: &Error) -> bool {
    matches!(
        e,
        Error::LoginRejected
            | Error::DavRedirect
            | Error::Certificate
            | Error::Tls
            | Error::Connect
            | Error::Timeout
    )
}

/// Kalenderfarbe nur als `#RRGGBB` (Rest verworfen).
fn clean_color(c: &str) -> Option<String> {
    let c = c.trim();
    let hex = c.strip_prefix('#')?;
    if hex.len() >= 6 && hex[..6].chars().all(|x| x.is_ascii_hexdigit()) {
        Some(format!("#{}", &hex[..6]).to_ascii_lowercase())
    } else {
        None
    }
}

pub(crate) fn classify(e: reqwest::Error) -> Error {
    if e.is_timeout() {
        return Error::Timeout;
    }
    // Zertifikatsfehler stecken in der Fehlerkette, teils in
    // verschachtelten io::Error.
    fn is_tls(s: &(dyn std::error::Error + 'static)) -> bool {
        if s.downcast_ref::<rustls::Error>().is_some() {
            return true;
        }
        if let Some(io) = s.downcast_ref::<std::io::Error>()
            && let Some(inner) = io.get_ref()
        {
            return is_tls(inner);
        }
        s.source().is_some_and(is_tls)
    }
    if is_tls(&e) {
        return Error::Certificate;
    }
    Error::Connect
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_adresse() {
        assert_eq!(
            parse_base("dav.example.org").unwrap().as_str(),
            "https://dav.example.org/"
        );
        assert_eq!(
            parse_base("https://dav.example.org/remote.php/dav?x=1#y")
                .unwrap()
                .as_str(),
            "https://dav.example.org/remote.php/dav/"
        );
        assert!(parse_base("http://dav.example.org").is_err());
        assert!(parse_base("ftp://dav.example.org").is_err());
        assert!(parse_base("https://user:pw@dav.example.org").is_err());
        assert!(parse_base("https://dav.example.org/a\nb").is_err());
        assert!(parse_base("").is_err());
    }

    #[test]
    fn farben() {
        assert_eq!(clean_color("#FF8800FF").as_deref(), Some("#ff8800"));
        assert_eq!(clean_color("red"), None);
        assert_eq!(clean_color("#12;x"), None);
    }
}
