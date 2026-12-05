//! Abonnierte Kalender (iCal-Adresse, `webcal://` oder `https://…ics`).
//!
//! - Nur lesbar: Termine kommen ausschließlich aus der abonnierten Datei;
//!   Anlegen, Bearbeiten und Löschen sind im Kern gesperrt.
//! - Abruf nur über HTTPS (`webcal://` wird zu `https://`), mit demselben
//!   TLS-Profil wie DAV und über den Relay, falls eingestellt. Keine
//!   Zugangsdaten, keine Cookies; höchstens drei Weiterleitungen, nur HTTPS.
//! - Die Adresse kann ein Geheimnis enthalten (private Kalender-Links); sie
//!   liegt nur im Tresor und erscheint nicht in Fehlermeldungen.
//! - Grenzen: 8 MiB, 200 000 Zeilen, 5000 Termine. Fremde Erinnerungen
//!   (`VALARM`) werden nicht übernommen.
//! - Jede Aktualisierung ersetzt die Termine vollständig (alles oder
//!   nichts): Eine fehlerhafte Datei lässt den bisherigen Stand stehen.

use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};
use url::Url;

use super::client::{CollectionKind, classify};
use super::ical::{self, Line};
use super::invite::{group_by_uid, object_of, zones_of};
use super::store::{self, Collection, DavAccount};
use crate::error::{Error, Result};
use crate::store::{Db, VaultDb};
use crate::tls::{self, Trust};

/// Höchstgröße der Kalenderdatei.
pub const MAX_FEED: usize = 8 * 1024 * 1024;
const MAX_FEED_LINES: usize = 200_000;
/// Höchstzahl Termine (UIDs) je Abo.
pub const MAX_FEED_EVENTS: usize = 5000;
/// Erlaubte Aktualisierungs-Takte in Minuten.
pub const REFRESH_MINUTES: [u32; 6] = [15, 30, 60, 180, 360, 1440];
/// Standard-Takt.
pub const DEFAULT_REFRESH: u32 = 60;
const TIMEOUT: Duration = Duration::from_secs(30);
/// Pfad der einen Sammlung eines Abos.
const HREF: &str = "subscription:";

fn invalid(msg: &'static str) -> Error {
    Error::InvalidInput(msg)
}

/// Prüft eine Abo-Adresse: `webcal://`, `webcals://` oder `https://`
/// (Ergebnis immer `https://`). Keine Benutzerdaten, kein Fragment.
pub fn normalize_url(s: &str) -> Result<Url> {
    let s = s.trim();
    if s.is_empty() || s.len() > 2048 || crate::account::has_control(s) {
        return Err(invalid("Kalenderadresse fehlt oder ist zu lang"));
    }
    let lower = s.to_ascii_lowercase();
    let https = if let Some(rest) = lower
        .strip_prefix("webcals://")
        .map(|_| &s["webcals://".len()..])
        .or_else(|| {
            lower
                .strip_prefix("webcal://")
                .map(|_| &s["webcal://".len()..])
        }) {
        format!("https://{rest}")
    } else {
        s.to_owned()
    };
    let u = Url::parse(&https).map_err(|_| invalid("Kalenderadresse ist ungültig"))?;
    if u.scheme() != "https" {
        return Err(invalid(
            "Nur verschlüsselte Kalenderadressen (https:// oder webcal://)",
        ));
    }
    if u.host_str().is_none_or(str::is_empty) || !u.username().is_empty() || u.password().is_some()
    {
        return Err(invalid("Kalenderadresse ist ungültig"));
    }
    let mut u = u;
    u.set_fragment(None);
    Ok(u)
}

/// Prüft den Namen eines Abos.
pub fn validate_name(name: &str) -> Result<()> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 100 || crate::account::has_control(name) {
        return Err(invalid("Name fehlt oder ist zu lang"));
    }
    Ok(())
}

/// Ergebnis des Zerlegens: ein Objekt je Termin (UID).
#[derive(Debug, Default)]
pub struct Feed {
    pub objects: Vec<(String, String)>,
    /// Übersprungene Termine (unlesbar oder zu groß).
    pub skipped: usize,
}

/// Nur die Zeitzonen, auf die die Teile eines Termins verweisen.
fn zones_for(all: &[Line], evs: &[Vec<Line>]) -> Vec<Line> {
    let used: Vec<String> = evs
        .iter()
        .flatten()
        .filter_map(|l| l.param("TZID").map(str::to_owned))
        .collect();
    if used.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (s, e) in ical::component_ranges(all, "VTIMEZONE") {
        let own = ical::own_lines(all, (s, e));
        let id = ical::get(&own, "TZID").map(|l| l.value.clone());
        if id.is_some_and(|id| used.contains(&id)) {
            out.extend_from_slice(&all[s..=e]);
        }
    }
    out
}

/// Zerlegt die Kalenderdatei in Termine (je UID ein Objekt mit den
/// benötigten Zeitzonen).
pub fn split_feed(data: &[u8]) -> Result<Feed> {
    if data.len() > MAX_FEED {
        return Err(invalid("Die Kalenderdatei ist zu groß (höchstens 8 MiB)."));
    }
    let data = data.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(data);
    let text = std::str::from_utf8(data)
        .map_err(|_| invalid("Die Kalenderdatei ist kein gültiger Text (UTF-8)."))?;
    let lines = ical::parse_limited(text, MAX_FEED, MAX_FEED_LINES).map_err(|e| match e {
        Error::Unparsable => invalid("Die Kalenderdatei hat zu viele Zeilen."),
        Error::MessageTooLarge => invalid("Die Kalenderdatei ist zu groß (höchstens 8 MiB)."),
        other => other,
    })?;
    let cal = *ical::component_ranges(&lines, "VCALENDAR")
        .first()
        .ok_or(invalid("Die Adresse liefert keine Kalenderdatei."))?;
    let inner = &lines[cal.0..=cal.1];
    let zones = zones_of(inner);
    let groups = group_by_uid(inner, MAX_FEED_EVENTS).ok_or(invalid(
        "Der Kalender enthält zu viele Termine (höchstens 5000).",
    ))?;
    let mut feed = Feed::default();
    for (uid, evs) in groups {
        let object = object_of(&zones_for(&zones, &evs), &evs);
        if object.len() > ical::MAX_OBJECT || ical::event(&object).is_err() {
            feed.skipped += 1;
            continue;
        }
        feed.objects.push((uid, object));
    }
    Ok(feed)
}

/// Lädt die Kalenderdatei (HTTPS, ohne Zugangsdaten, über den Relay falls
/// eingestellt, höchstens [`MAX_FEED`]).
pub async fn fetch(trust: &Trust, url: &Url) -> Result<Vec<u8>> {
    let tls = tls::client_config(trust)?;
    let client = crate::relay::http_builder(reqwest::Client::builder())?
        .tls_backend_preconfigured((*tls).clone())
        .https_only(true)
        .redirect(reqwest::redirect::Policy::limited(3))
        .timeout(TIMEOUT)
        .user_agent("SecureMailclient")
        .referer(false)
        .build()
        .map_err(|_| Error::Connect)?;
    let resp = client
        .get(url.clone())
        .header("Accept", "text/calendar, */*;q=0.1")
        .send()
        .await
        .map_err(classify)?;
    let status = resp.status();
    if status == reqwest::StatusCode::NOT_FOUND || status == reqwest::StatusCode::GONE {
        return Err(invalid("Unter der Adresse wurde kein Kalender gefunden."));
    }
    if !status.is_success() {
        return Err(Error::DavStatus(status.as_u16()));
    }
    if resp.content_length().is_some_and(|n| n > MAX_FEED as u64) {
        return Err(invalid("Die Kalenderdatei ist zu groß (höchstens 8 MiB)."));
    }
    let mut resp = resp;
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(classify)? {
        if body.len() + chunk.len() > MAX_FEED {
            return Err(invalid("Die Kalenderdatei ist zu groß (höchstens 8 MiB)."));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// Legt ein Abo an (noch ohne Termine).
pub fn create(conn: &mut Connection, name: &str, url: &Url, minutes: u32) -> Result<DavAccount> {
    validate_name(name)?;
    if !REFRESH_MINUTES.contains(&minutes) {
        return Err(invalid("Aktualisierungs-Takt ist ungültig"));
    }
    let exists: Option<String> = conn
        .query_row(
            "SELECT id FROM dav_accounts WHERE subscription = 1 AND url = ?1",
            [url.as_str()],
            |r| r.get(0),
        )
        .optional()?;
    if exists.is_some() {
        return Err(invalid("Dieser Kalender ist schon abonniert"));
    }
    let id = crate::account::new_id();
    let tx = conn.transaction()?;
    tx.execute(
        "INSERT INTO dav_accounts (id, name, url, username, refresh_minutes, subscription)
         VALUES (?1, ?2, ?3, '', ?4, 1)",
        params![id, name.trim(), url.as_str(), minutes],
    )?;
    tx.execute(
        "INSERT INTO dav_collections (account_id, kind, href, name) VALUES (?1, 'calendar', ?2, ?3)",
        params![id, HREF, name.trim()],
    )?;
    tx.commit()?;
    store::get_account(conn, &id)
}

/// Legt ein Abo samt Terminen an (alles oder nichts). Liefert das Konto
/// und die Zahl der übernommenen Termine.
pub fn store_new(
    conn: &mut Connection,
    name: &str,
    url: &Url,
    minutes: u32,
    feed: &Feed,
    at: i64,
) -> Result<(DavAccount, usize)> {
    let acc = create(conn, name, url, minutes)?;
    let fill = |c: &mut Connection| -> Result<usize> {
        let coll = store::collections_of(c, &acc.id)?
            .into_iter()
            .next()
            .ok_or(Error::NotFound)?;
        let (n, _) = replace(c, &coll, feed)?;
        store::set_synced(c, &acc.id, at)?;
        Ok(n)
    };
    match fill(conn) {
        Ok(n) => Ok((store::get_account(conn, &acc.id)?, n)),
        Err(e) => {
            // Kein leeres Abo zurücklassen.
            let _ = store::delete_account(conn, &acc.id);
            Err(e)
        }
    }
}

/// Ersetzt alle Termine des Abos (alles oder nichts). Liefert
/// (übernommen, entfernt).
pub fn replace(conn: &mut Connection, coll: &Collection, feed: &Feed) -> Result<(usize, usize)> {
    if !coll.subscription || coll.kind != CollectionKind::Calendar {
        return Err(invalid("Keine abonnierte Sammlung"));
    }
    let tx = conn.transaction()?;
    let mut keep: Vec<String> = Vec::with_capacity(feed.objects.len());
    for (uid, raw) in &feed.objects {
        // Name aus der UID abgeleitet (beliebige Zeichen in der UID).
        let href = format!("{HREF}{}", hex(&Sha256::digest(uid.as_bytes())));
        store::upsert_item(&tx, coll, &href, None, raw)?;
        keep.push(href);
    }
    let old: Vec<(i64, String)> = {
        let mut st = tx.prepare("SELECT id, href FROM dav_items WHERE collection_id = ?1")?;
        st.query_map([coll.id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?
    };
    let mut removed = 0;
    for (id, href) in old {
        if !keep.contains(&href) {
            store::delete_item(&tx, id)?;
            removed += 1;
        }
    }
    tx.commit()?;
    Ok((keep.len(), removed))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Ergebnis einer Aktualisierung.
#[derive(Clone, Debug, Default, serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RefreshReport {
    pub events: usize,
    pub removed: usize,
    pub skipped: usize,
}

/// Lädt das Abo neu und ersetzt seine Termine.
pub async fn refresh(trust: &Trust, db: &VaultDb, account_id: &str) -> Result<RefreshReport> {
    let acc = db.run(|c| store::get_account(c, account_id))?;
    if !acc.subscription {
        return Err(invalid("Kein abonnierter Kalender"));
    }
    let url = normalize_url(&acc.url)?;
    let data = fetch(trust, &url).await?;
    let feed = split_feed(&data)?;
    let (events, removed) = db.run(|c| {
        let coll = store::collections_of(c, account_id)?
            .into_iter()
            .next()
            .ok_or(Error::NotFound)?;
        let r = replace(c, &coll, &feed)?;
        store::set_synced(c, account_id, now())?;
        Ok(r)
    })?;
    Ok(RefreshReport {
        events,
        removed,
        skipped: feed.skipped,
    })
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adressen() {
        assert_eq!(
            normalize_url("webcal://cal.example.org/a.ics")
                .unwrap()
                .as_str(),
            "https://cal.example.org/a.ics"
        );
        assert_eq!(
            normalize_url("WEBCALS://cal.example.org/A.ics?k=1#x")
                .unwrap()
                .as_str(),
            "https://cal.example.org/A.ics?k=1"
        );
        assert!(normalize_url("https://cal.example.org/a.ics").is_ok());
        for bad in [
            "http://cal.example.org/a.ics",
            "ftp://cal.example.org/a.ics",
            "https://u:p@cal.example.org/a.ics",
            "file:///etc/passwd",
            "",
            "https://",
            "webcal://",
        ] {
            assert!(normalize_url(bad).is_err(), "{bad}");
        }
    }
}
