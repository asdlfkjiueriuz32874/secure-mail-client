//! Kalender und Kontakte über CalDAV/CardDAV.
//!
//! - Eigene DAV-Konten, unabhängig von Mailkonten; Zugangsdaten im
//!   Schlüsselbund, gebunden an Konto, Origin und Benutzer.
//! - Abgleich über ETags (Multiget nur für geänderte Einträge).
//! - Schreiben direkt zum Server mit `If-Match` bzw. `If-None-Match: *`.
//!   Lehnt der Server ab (412), bleiben beide Fassungen sichtbar, bis der
//!   Nutzer entscheidet.

pub mod client;
pub mod ical;
pub mod store;
pub mod xml;

use serde::Serialize;

use crate::error::{Error, Result};
use crate::store::{Db, VaultDb};
use client::{CollectionKind, DavClient};
use store::{Collection, Item};

/// Einträge je Multiget-Anfrage.
const MULTIGET_BATCH: usize = 50;

#[derive(Clone, Debug, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DavReport {
    pub collections: usize,
    pub changed: usize,
    pub removed: usize,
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
    let ctag = client.ctag(&coll.href).await.ok().flatten();
    if ctag.is_some() && ctag == coll.ctag {
        return Ok(report);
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
    for chunk in changed.chunks(MULTIGET_BATCH) {
        let items = client.multiget(coll.kind, &coll.href, chunk).await?;
        db.run(|c| {
            let tx = c.transaction()?;
            for (href, etag, data) in &items {
                // Nur angefragte Einträge übernehmen.
                if !chunk.contains(href) {
                    continue;
                }
                let etag = etag.clone().or_else(|| {
                    remote
                        .iter()
                        .find(|(h, _)| h == href)
                        .map(|(_, e)| e.clone())
                });
                store::upsert_item(&tx, coll, href, etag.as_deref(), data)?;
            }
            tx.commit()?;
            Ok(())
        })?;
        report.changed += items.len();
    }
    db.run(|c| {
        for h in &removed {
            store::delete_by_href(c, coll.id, h)?;
        }
        store::set_ctag(c, coll.id, ctag.as_deref())
    })?;
    report.removed = removed.len();
    Ok(report)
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
    }
    db.run(|c| store::set_synced(c, account_id, now()))?;
    Ok(total)
}

/// Neue eindeutige Kennung (UID und Dateiname).
pub fn new_uid() -> String {
    crate::account::new_id()
}

/// Neuer Eintrag in einer Sammlung.
pub async fn create(
    client: &DavClient,
    db: &VaultDb,
    coll: &Collection,
    uid: &str,
    data: &str,
) -> Result<i64> {
    let ext = match coll.kind {
        CollectionKind::Calendar => "ics",
        CollectionKind::Addressbook => "vcf",
    };
    let href = format!("{}{uid}.{ext}", coll.href);
    let etag = client.put(coll.kind, &href, data, None).await?;
    db.run(|c| store::upsert_item(c, coll, &href, etag.as_deref(), data))
}

/// Schreibt eine geänderte Fassung. Bei 412 wird die Serverfassung geladen
/// und die eigene als Konflikt aufbewahrt.
pub async fn update(client: &DavClient, db: &VaultDb, item: &Item, data: &str) -> Result<()> {
    let etag = match &item.etag {
        Some(e) => Some(e.clone()),
        // Ohne bekanntes ETag erst den aktuellen Stand holen.
        None => client.get(&item.href).await?.and_then(|(_, e)| e),
    };
    let Some(etag) = etag else {
        return Err(Error::DavConflict);
    };
    match client
        .put(item.collection.kind, &item.href, data, Some(&etag))
        .await
    {
        Ok(new_etag) => db.run(|c| {
            store::upsert_item(c, &item.collection, &item.href, new_etag.as_deref(), data)?;
            store::clear_conflict(c, item.id)
        }),
        Err(Error::DavConflict) => {
            let server = client.get(&item.href).await?;
            db.run(|c| {
                store::set_conflict(
                    c,
                    item,
                    server.as_ref().map(|(r, e)| (r.as_str(), e.as_deref())),
                    data,
                )
            })?;
            Err(Error::DavConflict)
        }
        Err(e) => Err(e),
    }
}

/// Löscht einen Eintrag. Wurde er auf dem Server geändert (412), wird die
/// Serverfassung übernommen und nichts gelöscht.
pub async fn delete(client: &DavClient, db: &VaultDb, item: &Item) -> Result<()> {
    match client.delete(&item.href, item.etag.as_deref()).await {
        Ok(()) => db.run(|c| store::delete_item(c, item.id)),
        Err(Error::DavConflict) => {
            if let Some((raw, etag)) = client.get(&item.href).await? {
                db.run(|c| {
                    store::upsert_item(c, &item.collection, &item.href, etag.as_deref(), &raw)
                })?;
            }
            Err(Error::DavConflict)
        }
        Err(e) => Err(e),
    }
}

/// Löst einen Konflikt: eigene Fassung erneut schreiben (gegen den aktuellen
/// Serverstand) oder verwerfen.
pub async fn resolve(client: &DavClient, db: &VaultDb, item: &Item, keep_mine: bool) -> Result<()> {
    let Some(mine) = &item.conflict_raw else {
        return Ok(());
    };
    if keep_mine {
        update(client, db, item, mine).await
    } else {
        db.run(|c| store::clear_conflict(c, item.id))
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
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum ItemView {
    Event {
        id: i64,
        collection_id: i64,
        server: Option<EventView>,
        /// Eigene, vom Server abgelehnte Fassung.
        mine: Option<EventView>,
    },
    Contact {
        id: i64,
        collection_id: i64,
        server: Option<ContactView>,
        mine: Option<ContactView>,
    },
}

fn event_view(raw: &str, local: &jiff::tz::TimeZone) -> Option<EventView> {
    let e = ical::event(raw).ok()?;
    let date = ical::iso_date;
    Some(EventView {
        start: e.start.epoch(local),
        end: e.end.epoch(local),
        start_date: date(&e.start),
        end_date: date(&e.end),
        all_day: e.all_day(),
        recurring: e.recurring(),
        summary: e.summary,
        location: e.location,
        description: e.description,
    })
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
    })
}

pub fn view(item: &Item, local: &jiff::tz::TimeZone) -> ItemView {
    match item.collection.kind {
        CollectionKind::Calendar => ItemView::Event {
            id: item.id,
            collection_id: item.collection.id,
            server: event_view(&item.raw, local),
            mine: item
                .conflict_raw
                .as_deref()
                .and_then(|r| event_view(r, local)),
        },
        CollectionKind::Addressbook => ItemView::Contact {
            id: item.id,
            collection_id: item.collection.id,
            server: contact_view(&item.raw),
            mine: item.conflict_raw.as_deref().and_then(contact_view),
        },
    }
}
