//! Ablage von DAV-Konten, Sammlungen und Einträgen im Tresor.

use std::collections::HashMap;

use jiff::tz::TimeZone;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

use super::client::{CollectionKind, Found};
use super::ical;
use crate::error::{Error, Result};

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DavAccount {
    pub id: String,
    pub name: String,
    pub url: String,
    pub username: String,
    pub last_sync: Option<i64>,
}

/// Prüft Name und Benutzer eines DAV-Kontos (Nutzereingabe).
pub fn validate(name: &str, username: &str) -> Result<()> {
    let (name, username) = (name.trim(), username.trim());
    if name.is_empty() || name.chars().count() > 100 || crate::account::has_control(name) {
        return Err(Error::InvalidInput("Kontoname fehlt oder ist zu lang"));
    }
    if username.is_empty() || username.len() > 254 || crate::account::has_control(username) {
        return Err(Error::InvalidInput(
            "Benutzername fehlt oder enthält Steuerzeichen",
        ));
    }
    Ok(())
}

pub fn create_account(
    conn: &Connection,
    name: &str,
    url: &str,
    username: &str,
) -> Result<DavAccount> {
    validate(name, username)?;
    let id = crate::account::new_id();
    conn.execute(
        "INSERT INTO dav_accounts (id, name, url, username) VALUES (?1, ?2, ?3, ?4)",
        params![id, name.trim(), url, username.trim()],
    )?;
    get_account(conn, &id)
}

fn account_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<DavAccount> {
    Ok(DavAccount {
        id: r.get(0)?,
        name: r.get(1)?,
        url: r.get(2)?,
        username: r.get(3)?,
        last_sync: r.get(4)?,
    })
}

pub fn get_account(conn: &Connection, id: &str) -> Result<DavAccount> {
    conn.query_row(
        "SELECT id, name, url, username, last_sync FROM dav_accounts WHERE id = ?1",
        [id],
        account_row,
    )
    .optional()?
    .ok_or(Error::AccountNotFound)
}

pub fn list_accounts(conn: &Connection) -> Result<Vec<DavAccount>> {
    let mut st = conn.prepare(
        "SELECT id, name, url, username, last_sync FROM dav_accounts ORDER BY created, name",
    )?;
    Ok(st
        .query_map([], account_row)?
        .collect::<rusqlite::Result<_>>()?)
}

pub fn delete_account(conn: &Connection, id: &str) -> Result<()> {
    if conn.execute("DELETE FROM dav_accounts WHERE id = ?1", [id])? == 0 {
        return Err(Error::AccountNotFound);
    }
    Ok(())
}

pub fn set_synced(conn: &Connection, id: &str, at: i64) -> Result<()> {
    conn.execute(
        "UPDATE dav_accounts SET last_sync = ?2 WHERE id = ?1",
        params![id, at],
    )?;
    Ok(())
}

/// Übernimmt die gefundenen Sammlungen. Bekannte behalten ID und Auswahl;
/// verschwundene werden samt Einträgen entfernt.
pub fn replace_collections(conn: &mut Connection, account_id: &str, found: &[Found]) -> Result<()> {
    let tx = conn.transaction()?;
    for f in found {
        tx.execute(
            "INSERT INTO dav_collections (account_id, kind, href, name, color)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (account_id, href) DO UPDATE SET kind = excluded.kind,
                 name = excluded.name, color = excluded.color",
            params![account_id, f.kind.as_str(), f.href, f.name, f.color],
        )?;
    }
    let keep: Vec<&str> = found.iter().map(|f| f.href.as_str()).collect();
    let existing: Vec<(i64, String)> = {
        let mut st = tx.prepare("SELECT id, href FROM dav_collections WHERE account_id = ?1")?;
        st.query_map([account_id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?
    };
    for (id, href) in existing {
        if !keep.contains(&href.as_str()) {
            tx.execute("DELETE FROM dav_collections WHERE id = ?1", [id])?;
        }
    }
    tx.commit()?;
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CollectionView {
    pub id: i64,
    pub account_id: String,
    pub kind: &'static str,
    pub name: String,
    pub color: Option<String>,
    pub enabled: bool,
    pub count: i64,
}

pub fn list_collections(conn: &Connection) -> Result<Vec<CollectionView>> {
    let mut st = conn.prepare(
        "SELECT c.id, c.account_id, c.kind, c.name, c.color, c.enabled,
                (SELECT count(*) FROM dav_items i WHERE i.collection_id = c.id)
         FROM dav_collections c JOIN dav_accounts a ON a.id = c.account_id
         ORDER BY a.created, c.kind, c.name",
    )?;
    Ok(st
        .query_map([], |r| {
            let kind: String = r.get(2)?;
            Ok(CollectionView {
                id: r.get(0)?,
                account_id: r.get(1)?,
                kind: CollectionKind::parse(&kind)
                    .unwrap_or(CollectionKind::Calendar)
                    .as_str(),
                name: r.get(3)?,
                color: r.get(4)?,
                enabled: r.get(5)?,
                count: r.get(6)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

pub fn set_enabled(conn: &Connection, id: i64, enabled: bool) -> Result<()> {
    if conn.execute(
        "UPDATE dav_collections SET enabled = ?2 WHERE id = ?1",
        params![id, enabled],
    )? == 0
    {
        return Err(Error::NotFound);
    }
    Ok(())
}

/// Sammlung mit allem, was Abgleich und Schreiben brauchen.
#[derive(Clone, Debug)]
pub struct Collection {
    pub id: i64,
    pub account_id: String,
    pub kind: CollectionKind,
    pub href: String,
    pub ctag: Option<String>,
}

fn collection_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Collection> {
    let kind: String = r.get(2)?;
    Ok(Collection {
        id: r.get(0)?,
        account_id: r.get(1)?,
        kind: CollectionKind::parse(&kind).unwrap_or(CollectionKind::Calendar),
        href: r.get(3)?,
        ctag: r.get(4)?,
    })
}

pub fn collection(conn: &Connection, id: i64) -> Result<Collection> {
    conn.query_row(
        "SELECT id, account_id, kind, href, ctag FROM dav_collections WHERE id = ?1",
        [id],
        collection_row,
    )
    .optional()?
    .ok_or(Error::NotFound)
}

pub fn collections_of(conn: &Connection, account_id: &str) -> Result<Vec<Collection>> {
    let mut st = conn.prepare(
        "SELECT id, account_id, kind, href, ctag FROM dav_collections WHERE account_id = ?1",
    )?;
    Ok(st
        .query_map([account_id], collection_row)?
        .collect::<rusqlite::Result<_>>()?)
}

pub fn set_ctag(conn: &Connection, id: i64, ctag: Option<&str>) -> Result<()> {
    conn.execute(
        "UPDATE dav_collections SET ctag = ?2 WHERE id = ?1",
        params![id, ctag],
    )?;
    Ok(())
}

/// Bekannte Einträge einer Sammlung: Pfad → ETag.
pub fn etags(conn: &Connection, collection_id: i64) -> Result<HashMap<String, Option<String>>> {
    let mut st = conn.prepare("SELECT href, etag FROM dav_items WHERE collection_id = ?1")?;
    let rows = st.query_map([collection_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Angezeigte Felder eines Eintrags (für Listen und Zeitfilter).
struct Fields {
    title: String,
    subtitle: String,
    start: Option<i64>,
    end: Option<i64>,
    recurring: bool,
}

fn fields(kind: CollectionKind, raw: &str) -> Fields {
    match kind {
        CollectionKind::Calendar => match ical::event(raw) {
            Ok(e) => {
                // Grobe Zeit für den Vorfilter (Ortszeit ±1 Tag wird beim Abfragen ergänzt).
                let s = e.start.epoch(&TimeZone::UTC);
                Fields {
                    title: e.summary.chars().take(300).collect(),
                    subtitle: e.location.chars().take(300).collect(),
                    start: Some(s),
                    end: Some(e.end.epoch(&TimeZone::UTC).max(s)),
                    recurring: e.recurring(),
                }
            }
            Err(_) => Fields {
                title: String::new(),
                subtitle: String::new(),
                start: None,
                end: None,
                recurring: false,
            },
        },
        CollectionKind::Addressbook => {
            let c = ical::contact(raw).unwrap_or_default();
            Fields {
                title: c.full_name.chars().take(300).collect(),
                subtitle: [
                    c.org.as_str(),
                    c.emails.first().map(|e| e.value.as_str()).unwrap_or(""),
                ]
                .iter()
                .filter(|s| !s.is_empty())
                .copied()
                .collect::<Vec<_>>()
                .join(" · ")
                .chars()
                .take(300)
                .collect(),
                start: None,
                end: None,
                recurring: false,
            }
        }
    }
}

/// Legt einen Eintrag an oder ersetzt die Serverfassung. Eine offene
/// Konfliktfassung bleibt erhalten.
pub fn upsert_item(
    conn: &Connection,
    coll: &Collection,
    href: &str,
    etag: Option<&str>,
    raw: &str,
) -> Result<i64> {
    if raw.len() > ical::MAX_OBJECT {
        return Err(Error::MessageTooLarge);
    }
    let f = fields(coll.kind, raw);
    conn.execute(
        "INSERT INTO dav_items (collection_id, href, etag, raw, title, subtitle, start_at, end_at, recurring)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
         ON CONFLICT (collection_id, href) DO UPDATE SET etag = excluded.etag, raw = excluded.raw,
             title = excluded.title, subtitle = excluded.subtitle, start_at = excluded.start_at,
             end_at = excluded.end_at, recurring = excluded.recurring",
        params![coll.id, href, etag, raw, f.title, f.subtitle, f.start, f.end, f.recurring],
    )?;
    Ok(conn.query_row(
        "SELECT id FROM dav_items WHERE collection_id = ?1 AND href = ?2",
        params![coll.id, href],
        |r| r.get(0),
    )?)
}

pub fn delete_by_href(conn: &Connection, collection_id: i64, href: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM dav_items WHERE collection_id = ?1 AND href = ?2",
        params![collection_id, href],
    )?;
    Ok(())
}

pub fn delete_item(conn: &Connection, id: i64) -> Result<()> {
    conn.execute("DELETE FROM dav_items WHERE id = ?1", [id])?;
    Ok(())
}

/// Ein Eintrag mit Sammlung.
#[derive(Clone, Debug)]
pub struct Item {
    pub id: i64,
    pub collection: Collection,
    pub href: String,
    pub etag: Option<String>,
    pub raw: String,
    pub conflict_raw: Option<String>,
}

pub fn item(conn: &Connection, id: i64) -> Result<Item> {
    let (cid, href, etag, raw, conflict_raw): (
        i64,
        String,
        Option<String>,
        String,
        Option<String>,
    ) = conn
        .query_row(
            "SELECT collection_id, href, etag, raw, conflict_raw FROM dav_items WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?
        .ok_or(Error::NotFound)?;
    Ok(Item {
        id,
        collection: collection(conn, cid)?,
        href,
        etag,
        raw,
        conflict_raw,
    })
}

/// Server hat die eigene Fassung abgelehnt (412): Serverfassung übernehmen,
/// eigene Fassung als Konflikt aufbewahren.
pub fn set_conflict(
    conn: &Connection,
    item: &Item,
    server: Option<(&str, Option<&str>)>,
    mine: &str,
) -> Result<()> {
    if let Some((raw, etag)) = server {
        upsert_item(conn, &item.collection, &item.href, etag, raw)?;
    }
    conn.execute(
        "UPDATE dav_items SET conflict_raw = ?2 WHERE id = ?1",
        params![item.id, mine],
    )?;
    Ok(())
}

pub fn clear_conflict(conn: &Connection, id: i64) -> Result<()> {
    conn.execute(
        "UPDATE dav_items SET conflict_raw = NULL WHERE id = ?1",
        [id],
    )?;
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EventOccurrence {
    pub item_id: i64,
    pub collection_id: i64,
    pub title: String,
    pub location: String,
    pub start: i64,
    pub end: i64,
    pub all_day: bool,
    pub recurring: bool,
    /// Wiederholung nur teilweise darstellbar.
    pub partial: bool,
    pub conflict: bool,
}

/// Termine aller eingeschalteten Kalender im Bereich `[from, to)`.
pub fn events_between(
    conn: &Connection,
    from: i64,
    to: i64,
    local: &TimeZone,
) -> Result<Vec<EventOccurrence>> {
    if to <= from || to - from > 400 * 86400 {
        return Err(Error::InvalidInput("Zeitraum ist ungültig"));
    }
    let mut st = conn.prepare(
        "SELECT i.id, i.collection_id, i.raw, i.conflict_raw IS NOT NULL
         FROM dav_items i JOIN dav_collections c ON c.id = i.collection_id
         WHERE c.kind = 'calendar' AND c.enabled = 1 AND i.start_at IS NOT NULL
           AND (i.recurring = 1 OR (i.start_at < ?2 + 86400 AND i.end_at > ?1 - 86400))",
    )?;
    let rows: Vec<(i64, i64, String, bool)> = st
        .query_map(params![from, to], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let mut out = Vec::new();
    for (id, cid, raw, conflict) in rows {
        let Ok(e) = ical::event(&raw) else { continue };
        let (occ, partial) = ical::occurrences(&e, from, to, local);
        for o in occ {
            out.push(EventOccurrence {
                item_id: id,
                collection_id: cid,
                title: e.summary.clone(),
                location: e.location.clone(),
                start: o.start,
                end: o.end,
                all_day: e.all_day(),
                recurring: e.recurring(),
                partial,
                conflict,
            });
        }
        if out.len() > 20_000 {
            break;
        }
    }
    out.sort_by_key(|o| (o.start, !o.all_day, o.item_id));
    Ok(out)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContactRow {
    pub id: i64,
    pub collection_id: i64,
    pub name: String,
    pub subtitle: String,
    pub conflict: bool,
}

/// Kontakte aller eingeschalteten Adressbücher, nach Name sortiert.
pub fn contacts(conn: &Connection) -> Result<Vec<ContactRow>> {
    let mut st = conn.prepare(
        "SELECT i.id, i.collection_id, i.title, i.subtitle, i.conflict_raw IS NOT NULL
         FROM dav_items i JOIN dav_collections c ON c.id = i.collection_id
         WHERE c.kind = 'addressbook' AND c.enabled = 1
         ORDER BY i.title COLLATE NOCASE, i.id",
    )?;
    Ok(st
        .query_map([], |r| {
            Ok(ContactRow {
                id: r.get(0)?,
                collection_id: r.get(1)?,
                name: r.get(2)?,
                subtitle: r.get(3)?,
                conflict: r.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}
