//! Kalender und Kontakte über CalDAV/CardDAV.
//!
//! - Eigene DAV-Konten, unabhängig von Mailkonten; Zugangsdaten im
//!   Schlüsselbund, gebunden an Konto, Origin und Benutzer.
//! - Abgleich über ETags (Multiget nur für geänderte Einträge).
//! - Lokale Änderungen werden im Tresor vorgemerkt und sofort mit `If-Match`
//!   bzw. `If-None-Match: *` gesendet. Ist der Server nicht erreichbar,
//!   bleiben sie in der Warteschlange und gehen beim nächsten Abgleich raus.
//! - Hat sich die Serverfassung inzwischen geändert (412), wird je Feld
//!   zusammengeführt (Drei-Wege mit der Fassung, auf der die Änderung
//!   beruht). Nur bei echtem Widerspruch bleiben beide Fassungen sichtbar,
//!   bis der Nutzer entscheidet.

pub mod client;
pub mod ical;
pub mod invite;
pub mod store;
pub mod subscription;
pub mod xml;

use serde::Serialize;

use crate::error::{Error, Result};
use crate::store::{Db, VaultDb};
use client::{CollectionKind, DavClient};
use store::{Collection, Item, Pending};

/// Einträge je Multiget-Anfrage.
const MULTIGET_BATCH: usize = 50;

#[derive(Clone, Debug, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DavReport {
    pub collections: usize,
    pub changed: usize,
    pub removed: usize,
    /// Gesendete lokale Änderungen.
    pub sent: usize,
    /// Neue Konflikte (beide Fassungen sichtbar).
    pub conflicts: usize,
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Sammlungen suchen und ablegen (beim Anlegen und vor jedem Abgleich).
pub async fn discover(client: &DavClient, db: &VaultDb, account_id: &str) -> Result<usize> {
    let found = client.discover().await?;
    db.run(|c| store::replace_collections(c, account_id, &found))?;
    Ok(found.len())
}

/// Gleicht eine Sammlung ab.
pub async fn sync_collection(
    client: &DavClient,
    db: &VaultDb,
    coll: &Collection,
) -> Result<DavReport> {
    let mut report = DavReport {
        collections: 1,
        ..Default::default()
    };
    // Zuerst eigene, noch nicht gesendete Änderungen.
    let flushed = flush_collection(client, db, coll.id).await?;
    report.sent = flushed.sent;
    report.conflicts = flushed.conflicts;
    if flushed.offline {
        return Err(Error::Connect);
    }
    // Stand der Sammlung. Nach eigenen Änderungen immer neu abgleichen.
    let (ctag, token) = if flushed.sent > 0 {
        (None, None)
    } else {
        client.state(&coll.href).await.unwrap_or_default()
    };
    if ctag.is_some() && ctag == coll.ctag {
        return Ok(report);
    }
    // Mit bekanntem sync-token (RFC 6578) nur die Änderungen holen. Lehnt
    // der Server ab (Token ungültig, Bericht nicht unterstützt), wird
    // vollständig abgeglichen.
    if let Some(old) = coll.sync_token.as_deref() {
        match client.sync_changes(&coll.href, old).await {
            Ok(ch) => {
                let local = db.run(|c| store::etags(c, coll.id))?;
                let changed: Vec<(String, String)> = ch
                    .changed
                    .into_iter()
                    .filter(|(h, e)| {
                        local
                            .get(h)
                            .is_none_or(|l| l.as_deref() != Some(e.as_str()))
                    })
                    // Einträge mit offenen lokalen Änderungen stehen nicht in
                    // `local`; `upsert_item` lässt sie ohnehin unberührt.
                    .collect();
                // Nur bekannte Einträge ohne offene Änderung entfernen.
                let removed: Vec<String> = ch
                    .removed
                    .into_iter()
                    .filter(|h| local.contains_key(h))
                    .collect();
                report.changed += fetch_into(client, db, coll, &changed).await?;
                db.run(|c| {
                    for h in &removed {
                        store::delete_by_href(c, coll.id, h)?;
                    }
                    store::set_ctag(c, coll.id, ctag.as_deref())?;
                    store::set_sync_token(c, coll.id, Some(&ch.token))
                })?;
                report.removed = removed.len();
                return Ok(report);
            }
            Err(e) if client::fatal(&e) => return Err(e),
            Err(_) => {
                db.run(|c| store::set_sync_token(c, coll.id, None))?;
            }
        }
    }
    let remote = client.etags(&coll.href).await?;
    let local = db.run(|c| store::etags(c, coll.id))?;
    let changed: Vec<String> = remote
        .iter()
        .filter(|(h, e)| {
            local
                .get(h)
                .is_none_or(|l| l.as_deref() != Some(e.as_str()))
        })
        .map(|(h, _)| h.clone())
        .collect();
    let removed: Vec<String> = local
        .keys()
        .filter(|h| !remote.iter().any(|(r, _)| r == *h))
        .cloned()
        .collect();
    let with_etags: Vec<(String, String)> = remote
        .iter()
        .filter(|(h, _)| changed.contains(h))
        .cloned()
        .collect();
    report.changed += fetch_into(client, db, coll, &with_etags).await?;
    db.run(|c| {
        for h in &removed {
            store::delete_by_href(c, coll.id, h)?;
        }
        store::set_ctag(c, coll.id, ctag.as_deref())?;
        store::set_sync_token(c, coll.id, token.as_deref())
    })?;
    report.removed = removed.len();
    Ok(report)
}

/// Lädt geänderte Einträge (Pfad, ETag aus der Liste) per Multiget und legt
/// sie ab. Gibt die Anzahl übernommener Einträge zurück.
async fn fetch_into(
    client: &DavClient,
    db: &VaultDb,
    coll: &Collection,
    changed: &[(String, String)],
) -> Result<usize> {
    let mut n = 0;
    let hrefs: Vec<String> = changed.iter().map(|(h, _)| h.clone()).collect();
    for chunk in hrefs.chunks(MULTIGET_BATCH) {
        let items = client.multiget(coll.kind, &coll.href, chunk).await?;
        db.run(|c| {
            let tx = c.transaction()?;
            for (href, etag, data) in &items {
                // Nur angefragte Einträge übernehmen.
                if !chunk.contains(href) {
                    continue;
                }
                let etag = etag.clone().or_else(|| {
                    changed
                        .iter()
                        .find(|(h, _)| h == href)
                        .map(|(_, e)| e.clone())
                });
                store::upsert_item(&tx, coll, href, etag.as_deref(), data)?;
            }
            tx.commit()?;
            Ok(())
        })?;
        n += items.len();
    }
    Ok(n)
}

/// Gleicht alle Sammlungen eines Kontos ab. Neue Sammlungen werden
/// übernommen; fällt die Suche aus, gelten die bekannten.
pub async fn sync_account(client: &DavClient, db: &VaultDb, account_id: &str) -> Result<DavReport> {
    match discover(client, db, account_id).await {
        Ok(_) | Err(Error::DavNothingFound) => {}
        Err(e) if client::fatal(&e) => return Err(e),
        Err(_) => {}
    }
    let mut total = DavReport::default();
    for coll in db.run(|c| store::collections_of(c, account_id))? {
        let r = sync_collection(client, db, &coll).await?;
        total.collections += r.collections;
        total.changed += r.changed;
        total.removed += r.removed;
        total.sent += r.sent;
        total.conflicts += r.conflicts;
    }
    db.run(|c| store::set_synced(c, account_id, now()))?;
    Ok(total)
}

/// Neue eindeutige Kennung (UID und Dateiname).
pub fn new_uid() -> String {
    crate::account::new_id()
}

/// Ergebnis einer lokalen Änderung.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    /// Vom Server angenommen.
    Sent,
    /// Mit Änderungen vom Server zusammengeführt und angenommen.
    Merged,
    /// Server nicht erreichbar: in der Warteschlange.
    Queued,
    /// Nur auf diesem Gerät gespeichert (lokale Sammlung, kein Server).
    Saved,
}

/// Vorübergehende Fehler: Änderung bleibt in der Warteschlange.
fn temporary(e: &Error) -> bool {
    matches!(e, Error::Connect | Error::Timeout)
        || matches!(e, Error::DavStatus(s) if *s >= 500 || *s == 408 || *s == 429)
}

/// Höchstzahl Zusammenführungen, wenn der Server währenddessen weiter ändert.
const MERGE_ROUNDS: usize = 3;

/// Sendet die offene Änderung eines Eintrags.
pub async fn flush_item(client: &DavClient, db: &VaultDb, id: i64) -> Result<Outcome> {
    let item = db.run(|c| store::item(c, id))?;
    let r = match item.pending {
        None => return Ok(Outcome::Sent),
        Some(Pending::Create) => flush_create(client, db, &item).await,
        Some(Pending::Update) => flush_update(client, db, item.clone()).await,
        Some(Pending::Delete) => flush_delete(client, db, &item).await,
    };
    match r {
        Err(e) if temporary(&e) => {
            let _ = db.run(|c| store::set_pending_error(c, id, &e.to_string()));
            Ok(Outcome::Queued)
        }
        Err(e @ (Error::DavConflict | Error::DavDeleteConflict | Error::Cancelled)) => Err(e),
        Err(e) => {
            // Dauerhafter Fehler: Änderung bleibt vorgemerkt, Fehler sichtbar.
            let _ = db.run(|c| store::set_pending_error(c, id, &e.to_string()));
            Err(e)
        }
        ok => ok,
    }
}

async fn flush_create(client: &DavClient, db: &VaultDb, item: &Item) -> Result<Outcome> {
    let etag = match client
        .put(item.collection.kind, &item.href, &item.raw, None)
        .await
    {
        // Pfad bereits belegt (praktisch ausgeschlossen bei Zufallskennung):
        // dauerhafter Fehler, Eintrag bleibt vorgemerkt.
        Err(Error::DavConflict) => return Err(Error::DavStatus(412)),
        r => r?,
    };
    db.run(|c| store::mark_synced(c, item, &item.raw, etag.as_deref()))?;
    Ok(Outcome::Sent)
}

async fn flush_update(client: &DavClient, db: &VaultDb, mut item: Item) -> Result<Outcome> {
    let event = item.collection.kind == CollectionKind::Calendar;
    let mut merged = false;
    for _ in 0..MERGE_ROUNDS {
        let attempt = match &item.etag {
            Some(e) => {
                client
                    .put(item.collection.kind, &item.href, &item.raw, Some(e))
                    .await
            }
            // Ohne bekanntes ETag: wie ein Widerspruch behandeln (Serverstand holen).
            None => Err(Error::DavConflict),
        };
        match attempt {
            Ok(etag) => {
                db.run(|c| store::mark_synced(c, &item, &item.raw, etag.as_deref()))?;
                return Ok(if merged {
                    Outcome::Merged
                } else {
                    Outcome::Sent
                });
            }
            Err(Error::DavConflict) => {}
            Err(e) => return Err(e),
        }
        // Serverfassung hat sich geändert: zusammenführen.
        let Some((server, setag)) = client.get(&item.href).await? else {
            db.run(|c| store::set_conflict(c, &item, None, &item.raw))?;
            return Err(Error::DavConflict);
        };
        let result = match &item.base_raw {
            Some(base) => ical::merge(event, base, &item.raw, &server, now())?,
            None => ical::Merge::Conflict,
        };
        match result {
            ical::Merge::Clean { changed: false, .. } => {
                db.run(|c| store::mark_synced(c, &item, &server, setag.as_deref()))?;
                return Ok(Outcome::Merged);
            }
            ical::Merge::Clean {
                data,
                changed: true,
            } => {
                db.run(|c| store::rebase(c, &item, &server, setag.as_deref(), &data))?;
                item = db.run(|c| store::item(c, item.id))?;
                merged = true;
            }
            ical::Merge::Conflict => {
                db.run(|c| {
                    store::set_conflict(c, &item, Some((&server, setag.as_deref())), &item.raw)
                })?;
                return Err(Error::DavConflict);
            }
        }
    }
    // Server ändert fortlaufend: als Widerspruch anzeigen.
    let server = client.get(&item.href).await?;
    db.run(|c| {
        store::set_conflict(
            c,
            &item,
            server.as_ref().map(|(r, e)| (r.as_str(), e.as_deref())),
            &item.raw,
        )
    })?;
    Err(Error::DavConflict)
}

async fn flush_delete(client: &DavClient, db: &VaultDb, item: &Item) -> Result<Outcome> {
    match client.delete(&item.href, item.etag.as_deref()).await {
        Ok(()) => {
            db.run(|c| store::delete_item(c, item.id))?;
            Ok(Outcome::Sent)
        }
        Err(Error::DavConflict) => {
            // Inzwischen auf dem Server geändert: nicht löschen, Serverfassung gilt.
            match client.get(&item.href).await? {
                Some((raw, etag)) => {
                    db.run(|c| store::mark_synced(c, item, &raw, etag.as_deref()))?
                }
                None => db.run(|c| store::delete_item(c, item.id))?,
            }
            Err(Error::DavDeleteConflict)
        }
        Err(e) => Err(e),
    }
}

/// Ergebnis beim Senden der Warteschlange einer Sammlung.
#[derive(Debug, Default)]
pub struct Flushed {
    pub sent: usize,
    pub conflicts: usize,
    /// Server nicht erreichbar: Rest bleibt in der Warteschlange.
    pub offline: bool,
}

/// Sendet alle offenen Änderungen einer Sammlung. Konflikte und dauerhafte
/// Fehler einzelner Einträge halten die übrigen nicht auf.
pub async fn flush_collection(
    client: &DavClient,
    db: &VaultDb,
    collection_id: i64,
) -> Result<Flushed> {
    let mut out = Flushed::default();
    for id in db.run(|c| store::pending_items(c, collection_id))? {
        match flush_item(client, db, id).await {
            Ok(Outcome::Queued) => {
                out.offline = true;
                break;
            }
            Ok(_) => out.sent += 1,
            Err(Error::DavConflict | Error::DavDeleteConflict) => out.conflicts += 1,
            Err(
                e @ (Error::Cancelled
                | Error::LoginRejected
                | Error::Certificate
                | Error::DavRedirect),
            ) => {
                return Err(e);
            }
            Err(_) => {}
        }
    }
    Ok(out)
}

/// Neuer Eintrag: lokal anlegen, dann senden.
pub async fn create(
    client: &DavClient,
    db: &VaultDb,
    coll: &Collection,
    uid: &str,
    data: &str,
) -> Result<(i64, Outcome)> {
    let ext = match coll.kind {
        CollectionKind::Calendar => "ics",
        CollectionKind::Addressbook => "vcf",
    };
    let href = format!("{}{uid}.{ext}", coll.href);
    let id = db.run(|c| store::local_create(c, coll, &href, data))?;
    Ok((id, flush_item(client, db, id).await?))
}

/// Geänderte Fassung: lokal vormerken, dann senden (mit Zusammenführen).
pub async fn update(client: &DavClient, db: &VaultDb, item: &Item, data: &str) -> Result<Outcome> {
    if item.conflict_raw.is_some() {
        return Err(Error::InvalidInput("Erst den offenen Konflikt lösen"));
    }
    db.run(|c| store::local_update(c, item, data))?;
    flush_item(client, db, item.id).await
}

/// Löschen: lokal vormerken, dann senden.
pub async fn delete(client: &DavClient, db: &VaultDb, item: &Item) -> Result<Outcome> {
    if !db.run(|c| store::local_delete(c, item))? {
        return Ok(Outcome::Sent);
    }
    flush_item(client, db, item.id).await
}

/// Neuer Eintrag in einer Sammlung nur auf diesem Gerät.
pub fn create_local(
    db: &VaultDb,
    coll: &Collection,
    uid: &str,
    data: &str,
) -> Result<(i64, Outcome)> {
    let id = db.run(|c| store::local_store_new(c, coll, uid, data))?;
    Ok((id, Outcome::Saved))
}

/// Geänderte Fassung eines Eintrags nur auf diesem Gerät.
pub fn update_local(db: &VaultDb, item: &Item, data: &str) -> Result<Outcome> {
    db.run(|c| store::local_store_update(c, item, data))?;
    Ok(Outcome::Saved)
}

/// Eintrag nur auf diesem Gerät löschen.
pub fn delete_local(db: &VaultDb, item: &Item) -> Result<Outcome> {
    db.run(|c| store::local_store_delete(c, item))?;
    Ok(Outcome::Saved)
}

/// Löst einen Konflikt: eigene Fassung erneut senden (gegen den aktuellen
/// Serverstand) oder verwerfen.
pub async fn resolve(
    client: &DavClient,
    db: &VaultDb,
    item: &Item,
    keep_mine: bool,
) -> Result<Outcome> {
    if item.conflict_raw.is_none() {
        return Ok(Outcome::Sent);
    }
    if keep_mine {
        db.run(|c| store::requeue_mine(c, item))?;
        flush_item(client, db, item.id).await
    } else {
        db.run(|c| store::clear_conflict(c, item))?;
        Ok(Outcome::Sent)
    }
}

// ---------------------------------------------------------------------------
// Ansichten für die Oberfläche

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EventView {
    pub summary: String,
    pub location: String,
    pub description: String,
    pub all_day: bool,
    pub start: i64,
    pub end: i64,
    /// Ganztägig: `YYYY-MM-DD`, Ende exklusiv.
    pub start_date: Option<String>,
    pub end_date: Option<String>,
    pub recurring: bool,
    /// Wiederholung des Haupttermins (nur bei wiederkehrenden Terminen).
    pub recurrence: Option<ical::RecurrenceInfo>,
    /// Web-Adressen aus der Notiz (Bug 30), geprüft; Öffnen nur über den Kern.
    /// Eintrag `n - 1` gehört zur Markierung `[n]` der HTML-Ansicht (#173);
    /// leer, wenn diese Nummer keine Web-Adresse ist.
    pub links: Vec<String>,
    /// Die Notiz liegt auch als HTML vor (`X-ALT-DESC`, #173).
    pub html_description: bool,
    /// Erinnerung des Termins (Feature 38).
    pub alarm: ical::AlarmChoice,
    /// Organisator und Teilnehmer mit Status (leer ohne Teilnehmer).
    pub organizer: Option<invite::Person>,
    pub attendees: Vec<invite::Person>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ContactView {
    pub full_name: String,
    pub given: String,
    pub family: String,
    pub org: String,
    pub emails: Vec<ical::Entry>,
    pub phones: Vec<ical::Entry>,
    pub note: String,
    pub keys: Vec<ContactKeyView>,
}

// `rename_all` benennt nur die Varianten um; die Felder der Varianten
// braucht die Oberfläche ebenfalls in camelCase (`collectionId`, #132).
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum ItemView {
    Event {
        id: i64,
        collection_id: i64,
        /// Gültige Fassung; bei Konflikt die Serverfassung (`None`: auf dem
        /// Server gelöscht).
        server: Option<Box<EventView>>,
        /// Eigene Fassung, die nicht automatisch zusammengeführt werden konnte.
        mine: Option<Box<EventView>>,
        /// Offene lokale Änderung (wartet auf den Server).
        pending: Option<Pending>,
        pending_error: Option<String>,
    },
    Contact {
        id: i64,
        collection_id: i64,
        server: Option<Box<ContactView>>,
        mine: Option<Box<ContactView>>,
        pending: Option<Pending>,
        pending_error: Option<String>,
    },
}

fn event_view(raw: &str, local: &jiff::tz::TimeZone) -> Option<EventView> {
    let e = ical::event(raw).ok()?;
    let date = ical::iso_date;
    let people = invite::people(raw);
    Some(EventView {
        organizer: people.organizer,
        attendees: people.attendees,
        start: e.start.epoch(local),
        end: e.end.epoch(local),
        start_date: date(&e.start),
        end_date: date(&e.end),
        all_day: e.all_day(),
        recurring: e.recurring(),
        recurrence: ical::recurrence_info(raw),
        links: description_links(raw, &e.description),
        html_description: ical::html_description(raw).is_some(),
        alarm: ical::alarm_choice(raw),
        summary: e.summary,
        location: e.location,
        description: e.description,
    })
}

/// Höchstzahl Links aus einem Text.
pub const MAX_TEXT_LINKS: usize = 50;
const MAX_LINK: usize = 2048;

/// Web-Adressen aus freiem Text (Notiz eines Termins): `http://`, `https://`
/// und `www.` (wird zu `https://`). Fremde Eingabe: nur gültige http(s)-
/// Adressen mit Host, ohne Steuer- und Richtungszeichen, höchstens
/// [`MAX_TEXT_LINKS`], je höchstens 2048 Zeichen, ohne Doppelte.
pub fn text_links(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (_, _, s) in link_words(text) {
        if !out.contains(&s) {
            out.push(s);
        }
        if out.len() >= MAX_TEXT_LINKS {
            break;
        }
    }
    out
}

/// Alle gültigen Web-Adressen in `text` mit Lage (Anfang, Ende in Bytes) und
/// normalisierter Form, in Textreihenfolge (auch Doppelte). Grundlage von
/// [`text_links`] und der Textansicht (#173), damit Nummern übereinstimmen.
fn link_words(text: &str) -> Vec<(usize, usize, String)> {
    let mut out = Vec::new();
    let base = text.as_ptr() as usize;
    let split = |c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '<' | '>' | '"' | '\'' | '`' | '{' | '}' | '|' | '\\' | '^'
            )
    };
    for word in text.split(split) {
        let w = word
            .trim_start_matches(['(', '['])
            .trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']']);
        // `w` ist ein Teilstück von `text`: Lage über den Abstand der Anfänge.
        let start = w.as_ptr() as usize - base;
        let lower = w.to_ascii_lowercase();
        let candidate = if lower.starts_with("https://") || lower.starts_with("http://") {
            w.to_owned()
        } else if lower.starts_with("www.") {
            format!("https://{w}")
        } else {
            continue;
        };
        if candidate.len() > MAX_LINK
            || candidate
                .chars()
                .any(|c| c.is_control() || crate::mime::is_bidi_control(c))
        {
            continue;
        }
        let Ok(url) = url::Url::parse(&candidate) else {
            continue;
        };
        if !matches!(url.scheme(), "http" | "https")
            || url.host_str().is_none_or(str::is_empty)
            || !url.username().is_empty()
            || url.password().is_some()
        {
            continue;
        }
        let s = url.to_string();
        if s.len() <= MAX_LINK {
            out.push((start, start + w.len(), s));
        }
    }
    out
}

/// Links der Notiz in Nummernreihenfolge: aus der HTML-Fassung, sonst aus
/// dem Text. Dieselbe Quelle wie [`event_description`].
fn description_links(raw: &str, text: &str) -> Vec<String> {
    match ical::html_description(raw).map(|h| crate::html_view::render_fragment(&h)) {
        Some(Ok(r)) => numbered_links(&r.links),
        _ => text_links(text),
    }
}

/// Links nach Nummer (`[n]` → Eintrag `n - 1`); nur Web-Adressen, andere
/// Ziele (z. B. `mailto:`) und fehlende Nummern bleiben leer.
fn numbered_links(links: &[crate::html_view::Link]) -> Vec<String> {
    let max = links
        .iter()
        .map(|l| l.number)
        .max()
        .unwrap_or(0)
        .min(MAX_TEXT_LINKS);
    let mut out = vec![String::new(); max];
    for l in links {
        let web = l.href.starts_with("https://") || l.href.starts_with("http://");
        if web && l.number >= 1 && l.number <= max && l.href.len() <= MAX_LINK {
            out[l.number - 1].clone_from(&l.href);
        }
    }
    out
}

/// Notiz eines Termins als abgeschottetes HTML-Dokument (#173).
pub struct EventDescription {
    /// Vollständiges Dokument für `smc-html` (CSP-Sandbox).
    pub html: String,
    /// Wie [`EventView::links`].
    pub links: Vec<String>,
}

/// Notiz immer als HTML: die HTML-Fassung (`X-ALT-DESC`) mit denselben
/// Regeln wie Mails bereinigt (Links nummeriert und nicht anklickbar, fremde
/// Bilder nie geladen); sonst der Text, maskiert, mit Zeilenumbrüchen und
/// nummerierten Web-Adressen. `None` ohne Notiz.
pub fn event_description(raw: &str) -> Result<Option<EventDescription>> {
    if let Some(html) = ical::html_description(raw)
        && let Ok(r) = crate::html_view::render_fragment(&html)
    {
        return Ok(Some(EventDescription {
            links: numbered_links(&r.links),
            html: r.html,
        }));
    }
    let text = ical::event(raw)?.description;
    if text.trim().is_empty() {
        return Ok(None);
    }
    if text.len() > crate::mime::MAX_TEXT {
        return Err(Error::MessageTooLarge);
    }
    let links = text_links(&text);
    let mut body = String::with_capacity(text.len() + 64);
    body.push_str("<div class=\"smc-text\">");
    let mut pos = 0;
    for (start, end, url) in link_words(&text) {
        let Some(i) = links.iter().position(|l| *l == url) else {
            continue;
        };
        body.push_str(&html_escape(&text[pos..start]));
        body.push_str("<span class=\"smc-link\">");
        body.push_str(&html_escape(&text[start..end]));
        body.push_str(&format!("<sup class=\"smc-ref\">[{}]</sup></span>", i + 1));
        pos = end;
    }
    body.push_str(&html_escape(&text[pos..]));
    body.push_str("</div>");
    Ok(Some(EventDescription {
        html: crate::html_view::event_document(&body),
        links,
    }))
}

/// Maskiert Text für HTML; Steuer- und Richtungszeichen (außer Umbruch und
/// Tab) entfallen.
fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            '\n' | '\t' => out.push(c),
            c if c.is_control() || crate::mime::is_bidi_control(c) => {}
            c => out.push(c),
        }
    }
    out
}

/// Schlüssel eines Kontakts für die Anzeige. Fremde Daten: nur Fingerabdruck
/// und Kennungen werden ausgewertet, nichts wird automatisch importiert.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ContactKeyView {
    pub index: usize,
    pub openpgp: bool,
    /// Fingerabdruck (hex), wenn die Daten lesbar sind.
    pub fingerprint: Option<String>,
    pub user_ids: Vec<String>,
    pub emails: Vec<String>,
    /// Verweis statt eingebetteter Daten (nur http/https angezeigt).
    pub uri: Option<String>,
    /// Enthält private Schlüsselteile (wird nie importiert).
    pub secret: bool,
}

fn key_view(k: ical::ContactKey) -> ContactKeyView {
    use sequoia_openpgp::parse::Parse;
    let cert = k
        .data
        .as_deref()
        .filter(|_| k.openpgp)
        .and_then(|d| sequoia_openpgp::Cert::from_bytes(d).ok());
    let user_ids: Vec<String> = cert
        .iter()
        .flat_map(|c| c.userids())
        .take(20)
        .map(|u| ical::clean_text(&String::from_utf8_lossy(u.userid().value())))
        .collect();
    ContactKeyView {
        index: k.index,
        openpgp: k.openpgp,
        fingerprint: cert.as_ref().map(|c| c.fingerprint().to_hex()),
        emails: user_ids
            .iter()
            .filter_map(|u| crate::openpgp::keys::email_of(u))
            .collect(),
        user_ids,
        uri: k
            .uri
            .filter(|u| u.starts_with("https://") || u.starts_with("http://")),
        secret: cert.as_ref().is_some_and(|c| c.is_tsk()),
    }
}

/// Eingebetteter öffentlicher OpenPGP-Schlüssel eines Kontakts (für die
/// Übernahme in den Schlüsselbund). Private Teile werden abgelehnt.
pub fn contact_public_key(raw: &str, index: usize) -> Result<Vec<u8>> {
    use sequoia_openpgp::parse::Parse;
    let k = ical::contact(raw)?
        .keys
        .into_iter()
        .find(|k| k.index == index && k.openpgp)
        .ok_or(Error::InvalidInput("Kein eingebetteter OpenPGP-Schlüssel"))?;
    let data = k
        .data
        .ok_or(Error::InvalidInput("Kein eingebetteter OpenPGP-Schlüssel"))?;
    let cert = sequoia_openpgp::Cert::from_bytes(&data)
        .map_err(|_| Error::InvalidKey("keine OpenPGP-Schlüssel erkannt"))?;
    if cert.is_tsk() {
        return Err(Error::InvalidInput(
            "Der Kontakt enthält einen privaten Schlüssel; er wird nicht übernommen",
        ));
    }
    Ok(data)
}

fn contact_view(raw: &str) -> Option<ContactView> {
    let c = ical::contact(raw).ok()?;
    Some(ContactView {
        full_name: c.full_name,
        given: c.given,
        family: c.family,
        org: c.org,
        emails: c.emails,
        phones: c.phones,
        note: c.note,
        keys: c.keys.into_iter().map(key_view).collect(),
    })
}

pub fn view(item: &Item, local: &jiff::tz::TimeZone) -> ItemView {
    let current = (!item.server_gone).then_some(item.raw.as_str());
    match item.collection.kind {
        CollectionKind::Calendar => ItemView::Event {
            id: item.id,
            collection_id: item.collection.id,
            server: current.and_then(|r| event_view(r, local)).map(Box::new),
            mine: item
                .conflict_raw
                .as_deref()
                .and_then(|r| event_view(r, local))
                .map(Box::new),
            pending: item.pending,
            pending_error: item.pending_error.clone(),
        },
        CollectionKind::Addressbook => ItemView::Contact {
            id: item.id,
            collection_id: item.collection.id,
            server: current.and_then(contact_view).map(Box::new),
            mine: item
                .conflict_raw
                .as_deref()
                .and_then(contact_view)
                .map(Box::new),
            pending: item.pending,
            pending_error: item.pending_error.clone(),
        },
    }
}
