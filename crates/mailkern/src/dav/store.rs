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
    /// Abgleich-Takt in Minuten (1, 5, 10, 30 oder 60; bei Abos
    /// 15, 30, 60, 180, 360 oder 1440).
    pub sync_minutes: u32,
    /// Nur auf diesem Gerät (kein Server, nie abgeglichen).
    pub local: bool,
    /// Abonnierter Kalender (iCal-Adresse, nur lesbar).
    pub subscription: bool,
}

/// Erlaubte Abgleich-Takte in Minuten.
pub const SYNC_MINUTES: [u32; 5] = [1, 5, 10, 30, 60];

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
        sync_minutes: r.get(5)?,
        local: r.get(6)?,
        subscription: r.get(7)?,
    })
}

pub fn get_account(conn: &Connection, id: &str) -> Result<DavAccount> {
    conn.query_row(
        "SELECT id, name, url, username, last_sync,
                CASE WHEN subscription = 1 THEN refresh_minutes ELSE sync_minutes END,
                local, subscription
         FROM dav_accounts WHERE id = ?1",
        [id],
        account_row,
    )
    .optional()?
    .ok_or(Error::AccountNotFound)
}

/// DAV-Konten mit Server (ohne das Konto für Daten nur auf diesem Gerät).
pub fn list_accounts(conn: &Connection) -> Result<Vec<DavAccount>> {
    let mut st = conn.prepare(
        "SELECT id, name, url, username, last_sync,
                CASE WHEN subscription = 1 THEN refresh_minutes ELSE sync_minutes END,
                local, subscription
         FROM dav_accounts WHERE local = 0 ORDER BY created, name",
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

pub fn set_sync_minutes(conn: &Connection, id: &str, minutes: u32) -> Result<()> {
    let acc = get_account(conn, id)?;
    let allowed: &[u32] = if acc.subscription {
        &super::subscription::REFRESH_MINUTES
    } else {
        &SYNC_MINUTES
    };
    if !allowed.contains(&minutes) {
        return Err(Error::InvalidInput("Abgleich-Takt ist ungültig"));
    }
    let sql = if acc.subscription {
        "UPDATE dav_accounts SET refresh_minutes = ?2 WHERE id = ?1"
    } else {
        "UPDATE dav_accounts SET sync_minutes = ?2 WHERE id = ?1"
    };
    if conn.execute(sql, params![id, minutes])? == 0 {
        return Err(Error::AccountNotFound);
    }
    Ok(())
}

/// Anzahl offener lokaler Änderungen eines Kontos.
pub fn pending_count(conn: &Connection, account_id: &str) -> Result<i64> {
    Ok(conn.query_row(
        "SELECT count(*) FROM dav_items i JOIN dav_collections c ON c.id = i.collection_id
         WHERE c.account_id = ?1 AND i.pending IS NOT NULL",
        [account_id],
        |r| r.get(0),
    )?)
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
    /// Farbe vom Server (`calendar-color`), geprüft.
    pub color: Option<String>,
    /// Auf diesem Gerät gewählte Farbe (Schlüssel aus [`COLOR_KEYS`]).
    pub color_key: Option<String>,
    pub enabled: bool,
    pub count: i64,
    /// Nur auf diesem Gerät.
    pub local: bool,
    /// Nur lesbar (abonnierter Kalender).
    pub readonly: bool,
}

pub fn list_collections(conn: &Connection) -> Result<Vec<CollectionView>> {
    let mut st = conn.prepare(
        "SELECT c.id, c.account_id, c.kind, c.name, c.color, c.enabled,
                (SELECT count(*) FROM dav_items i WHERE i.collection_id = c.id), a.local,
                a.subscription, k.color
         FROM dav_collections c JOIN dav_accounts a ON a.id = c.account_id
         LEFT JOIN dav_collection_colors k ON k.collection_id = c.id
         WHERE a.active = 1
         ORDER BY a.local DESC, a.created, c.kind, c.name",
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
                color_key: r.get(9)?,
                enabled: r.get(5)?,
                count: r.get(6)?,
                local: r.get(7)?,
                readonly: r.get(8)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

/// Feste Palette für Kalender und Adressbücher (Namen der CSS-Variablen
/// `--cal-<name>` der Oberfläche).
pub const COLOR_KEYS: [&str; 8] = [
    "red", "orange", "yellow", "green", "blue", "purple", "brown", "graphite",
];

/// Setzt die Farbe einer Sammlung auf diesem Gerät (`None`: Ausgangswert).
/// Getrennt von `dav_collections`, damit der Abgleich sie nicht überschreibt.
pub fn set_color(conn: &Connection, id: i64, key: Option<&str>) -> Result<()> {
    let exists: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM dav_collections WHERE id = ?1)",
        [id],
        |r| r.get(0),
    )?;
    if !exists {
        return Err(Error::NotFound);
    }
    match key {
        None => {
            conn.execute(
                "DELETE FROM dav_collection_colors WHERE collection_id = ?1",
                [id],
            )?;
        }
        Some(k) => {
            if !COLOR_KEYS.contains(&k) {
                return Err(Error::InvalidInput("Farbe ist nicht in der Palette"));
            }
            conn.execute(
                "INSERT INTO dav_collection_colors (collection_id, color) VALUES (?1, ?2)
                 ON CONFLICT (collection_id) DO UPDATE SET color = excluded.color",
                params![id, k],
            )?;
        }
    }
    Ok(())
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
    /// Nur auf diesem Gerät: Änderungen gehen nie an einen Server.
    pub local: bool,
    /// Letzter `sync-token` (RFC 6578), falls der Server ihn anbietet.
    pub sync_token: Option<String>,
    /// Abonnierter Kalender: nur lesbar, nie per DAV abgeglichen.
    pub subscription: bool,
}

impl Collection {
    /// Sperrt Änderungen durch den Nutzer an abonnierten Kalendern.
    pub fn require_writable(&self) -> Result<()> {
        if self.subscription {
            Err(Error::InvalidInput("Abonnierte Kalender sind nur lesbar"))
        } else {
            Ok(())
        }
    }
}

fn collection_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Collection> {
    let kind: String = r.get(2)?;
    Ok(Collection {
        id: r.get(0)?,
        account_id: r.get(1)?,
        kind: CollectionKind::parse(&kind).unwrap_or(CollectionKind::Calendar),
        href: r.get(3)?,
        ctag: r.get(4)?,
        local: r.get(5)?,
        sync_token: r.get(6)?,
        subscription: r.get(7)?,
    })
}

pub fn collection(conn: &Connection, id: i64) -> Result<Collection> {
    conn.query_row(
        "SELECT c.id, c.account_id, c.kind, c.href, c.ctag, a.local, c.sync_token, a.subscription
         FROM dav_collections c JOIN dav_accounts a ON a.id = c.account_id WHERE c.id = ?1",
        [id],
        collection_row,
    )
    .optional()?
    .ok_or(Error::NotFound)
}

pub fn collections_of(conn: &Connection, account_id: &str) -> Result<Vec<Collection>> {
    let mut st = conn.prepare(
        "SELECT c.id, c.account_id, c.kind, c.href, c.ctag, a.local, c.sync_token, a.subscription
         FROM dav_collections c JOIN dav_accounts a ON a.id = c.account_id
         WHERE c.account_id = ?1",
    )?;
    Ok(st
        .query_map([account_id], collection_row)?
        .collect::<rusqlite::Result<_>>()?)
}

/// Speichert den `sync-token` (RFC 6578); `None` löscht ihn.
pub fn set_sync_token(conn: &Connection, id: i64, token: Option<&str>) -> Result<()> {
    let token = token.filter(|t| t.len() <= 1024 && !t.chars().any(char::is_control));
    conn.execute(
        "UPDATE dav_collections SET sync_token = ?2 WHERE id = ?1",
        params![id, token],
    )?;
    Ok(())
}

pub fn set_ctag(conn: &Connection, id: i64, ctag: Option<&str>) -> Result<()> {
    conn.execute(
        "UPDATE dav_collections SET ctag = ?2 WHERE id = ?1",
        params![id, ctag],
    )?;
    Ok(())
}

/// Bekannte, abgeglichene Einträge einer Sammlung: Pfad → ETag. Einträge mit
/// offenen lokalen Änderungen oder vom Server gelöschte Konflikte fehlen
/// (sie werden nicht vom Abgleich überschrieben oder entfernt).
pub fn etags(conn: &Connection, collection_id: i64) -> Result<HashMap<String, Option<String>>> {
    let mut st = conn.prepare(
        "SELECT href, etag FROM dav_items
         WHERE collection_id = ?1 AND pending IS NULL AND server_gone = 0",
    )?;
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

/// Legt einen Eintrag aus dem Abgleich an oder ersetzt die Serverfassung.
/// Eine offene Konfliktfassung bleibt erhalten; Einträge mit offenen lokalen
/// Änderungen werden nicht überschrieben.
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
             end_at = excluded.end_at, recurring = excluded.recurring
         WHERE dav_items.pending IS NULL",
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

/// Offene lokale Änderung.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Pending {
    Create,
    Update,
    Delete,
}

impl Pending {
    fn parse(s: Option<String>) -> Option<Pending> {
        match s.as_deref() {
            Some("create") => Some(Pending::Create),
            Some("update") => Some(Pending::Update),
            Some("delete") => Some(Pending::Delete),
            _ => None,
        }
    }
}

/// Ein Eintrag mit Sammlung.
#[derive(Clone, Debug)]
pub struct Item {
    pub id: i64,
    pub collection: Collection,
    pub href: String,
    /// ETag der zuletzt bekannten Serverfassung.
    pub etag: Option<String>,
    /// Lokal gültige Fassung.
    pub raw: String,
    pub conflict_raw: Option<String>,
    pub pending: Option<Pending>,
    /// Serverfassung, auf der die offene Änderung beruht.
    pub base_raw: Option<String>,
    pub pending_error: Option<String>,
    pub server_gone: bool,
}

pub fn item(conn: &Connection, id: i64) -> Result<Item> {
    type Row = (
        i64,
        String,
        Option<String>,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        bool,
    );
    let r: Row = conn
        .query_row(
            "SELECT collection_id, href, etag, raw, conflict_raw, pending, base_raw, pending_error,
                    server_gone
             FROM dav_items WHERE id = ?1",
            [id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                ))
            },
        )
        .optional()?
        .ok_or(Error::NotFound)?;
    Ok(Item {
        id,
        collection: collection(conn, r.0)?,
        href: r.1,
        etag: r.2,
        raw: r.3,
        conflict_raw: r.4,
        pending: Pending::parse(r.5),
        base_raw: r.6,
        pending_error: r.7,
        server_gone: r.8,
    })
}

/// Offene lokale Änderungen einer Sammlung (älteste zuerst).
pub fn pending_items(conn: &Connection, collection_id: i64) -> Result<Vec<i64>> {
    let mut st = conn.prepare(
        "SELECT id FROM dav_items WHERE collection_id = ?1 AND pending IS NOT NULL ORDER BY id",
    )?;
    Ok(st
        .query_map([collection_id], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

fn write_fields(conn: &Connection, id: i64, kind: CollectionKind, raw: &str) -> Result<()> {
    let f = fields(kind, raw);
    conn.execute(
        "UPDATE dav_items SET title = ?2, subtitle = ?3, start_at = ?4, end_at = ?5, recurring = ?6
         WHERE id = ?1",
        params![id, f.title, f.subtitle, f.start, f.end, f.recurring],
    )?;
    Ok(())
}

/// Neuer Eintrag, lokal angelegt; wird beim nächsten Senden übertragen.
pub fn local_create(conn: &Connection, coll: &Collection, href: &str, raw: &str) -> Result<i64> {
    coll.require_writable()?;

    if raw.len() > ical::MAX_OBJECT {
        return Err(Error::MessageTooLarge);
    }
    conn.execute(
        "INSERT INTO dav_items (collection_id, href, raw, pending) VALUES (?1, ?2, ?3, 'create')",
        params![coll.id, href, raw],
    )?;
    let id = conn.last_insert_rowid();
    write_fields(conn, id, coll.kind, raw)?;
    Ok(id)
}

/// Lokale Änderung vormerken. Die Serverfassung bleibt als Grundlage für
/// das Zusammenführen erhalten.
pub fn local_update(conn: &Connection, item: &Item, raw: &str) -> Result<()> {
    item.collection.require_writable()?;

    if raw.len() > ical::MAX_OBJECT {
        return Err(Error::MessageTooLarge);
    }
    conn.execute(
        "UPDATE dav_items SET
             base_raw = CASE WHEN pending IS NULL THEN raw ELSE base_raw END,
             pending = CASE WHEN pending = 'create' THEN 'create' ELSE 'update' END,
             raw = ?2, pending_error = NULL
         WHERE id = ?1",
        params![item.id, raw],
    )?;
    write_fields(conn, item.id, item.collection.kind, raw)
}

/// Lokales Löschen vormerken. Nie gesendete Einträge verschwinden sofort.
/// Gibt `true` zurück, wenn der Eintrag noch an den Server gemeldet werden muss.
pub fn local_delete(conn: &Connection, item: &Item) -> Result<bool> {
    item.collection.require_writable()?;

    if item.pending == Some(Pending::Create) {
        delete_item(conn, item.id)?;
        return Ok(false);
    }
    conn.execute(
        "UPDATE dav_items SET
             base_raw = CASE WHEN pending IS NULL THEN raw ELSE base_raw END,
             pending = 'delete', pending_error = NULL
         WHERE id = ?1",
        [item.id],
    )?;
    Ok(true)
}

/// Server hat die Fassung angenommen bzw. die Serverfassung gilt.
pub fn mark_synced(conn: &Connection, item: &Item, raw: &str, etag: Option<&str>) -> Result<()> {
    conn.execute(
        "UPDATE dav_items SET raw = ?2, etag = ?3, pending = NULL, base_raw = NULL,
             pending_error = NULL, server_gone = 0, conflict_raw = NULL
         WHERE id = ?1",
        params![item.id, raw, etag],
    )?;
    write_fields(conn, item.id, item.collection.kind, raw)
}

/// Neue Serverfassung als Grundlage, eigene (zusammengeführte) Fassung
/// bleibt vorgemerkt.
pub fn rebase(
    conn: &Connection,
    item: &Item,
    server: &str,
    etag: Option<&str>,
    mine: &str,
) -> Result<()> {
    conn.execute(
        "UPDATE dav_items SET raw = ?2, etag = ?3, base_raw = ?4, pending = 'update',
             pending_error = NULL
         WHERE id = ?1",
        params![item.id, mine, etag, server],
    )?;
    write_fields(conn, item.id, item.collection.kind, mine)
}

pub fn set_pending_error(conn: &Connection, id: i64, msg: &str) -> Result<()> {
    conn.execute(
        "UPDATE dav_items SET pending_error = ?2 WHERE id = ?1",
        params![id, msg],
    )?;
    Ok(())
}

/// Widerspruch: Serverfassung (oder „auf dem Server gelöscht“) gilt lokal,
/// die eigene Fassung bleibt als Konflikt erhalten, bis entschieden wird.
pub fn set_conflict(
    conn: &Connection,
    item: &Item,
    server: Option<(&str, Option<&str>)>,
    mine: &str,
) -> Result<()> {
    match server {
        Some((raw, etag)) => {
            conn.execute(
                "UPDATE dav_items SET raw = ?2, etag = ?3, conflict_raw = ?4, pending = NULL,
                     base_raw = NULL, pending_error = NULL, server_gone = 0
                 WHERE id = ?1",
                params![item.id, raw, etag, mine],
            )?;
            write_fields(conn, item.id, item.collection.kind, raw)
        }
        None => {
            conn.execute(
                "UPDATE dav_items SET raw = ?2, etag = NULL, conflict_raw = ?2, pending = NULL,
                     base_raw = NULL, pending_error = NULL, server_gone = 1
                 WHERE id = ?1",
                params![item.id, mine],
            )?;
            write_fields(conn, item.id, item.collection.kind, mine)
        }
    }
}

/// Eigene Fassung erneut vormerken (Konflikt: „Meine Fassung übernehmen“).
pub fn requeue_mine(conn: &Connection, item: &Item) -> Result<()> {
    let Some(mine) = &item.conflict_raw else {
        return Ok(());
    };
    if item.server_gone {
        conn.execute(
            "UPDATE dav_items SET raw = ?2, etag = NULL, pending = 'create', base_raw = NULL,
                 conflict_raw = NULL, server_gone = 0, pending_error = NULL
             WHERE id = ?1",
            params![item.id, mine],
        )?;
    } else {
        conn.execute(
            "UPDATE dav_items SET base_raw = raw, raw = ?2, pending = 'update',
                 conflict_raw = NULL, pending_error = NULL
             WHERE id = ?1",
            params![item.id, mine],
        )?;
    }
    write_fields(conn, item.id, item.collection.kind, mine)
}

/// Konflikt zugunsten der Serverfassung auflösen.
pub fn clear_conflict(conn: &Connection, item: &Item) -> Result<()> {
    if item.server_gone {
        return delete_item(conn, item.id);
    }
    conn.execute(
        "UPDATE dav_items SET conflict_raw = NULL WHERE id = ?1",
        [item.id],
    )?;
    Ok(())
}

/// Offene lokale Änderung verwerfen (z. B. nach dauerhaftem Serverfehler).
pub fn discard_pending(conn: &Connection, item: &Item) -> Result<()> {
    match item.pending {
        None => Ok(()),
        Some(Pending::Create) => delete_item(conn, item.id),
        Some(_) => {
            let base = item.base_raw.as_deref().unwrap_or(&item.raw);
            conn.execute(
                "UPDATE dav_items SET raw = ?2, pending = NULL, base_raw = NULL, pending_error = NULL
                 WHERE id = ?1",
                params![item.id, base],
            )?;
            write_fields(conn, item.id, item.collection.kind, base)
        }
    }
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
    /// Lokale Änderung wartet auf den Server.
    pub pending: bool,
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
        "SELECT i.id, i.collection_id, i.raw, i.conflict_raw IS NOT NULL, i.pending IS NOT NULL
         FROM dav_items i JOIN dav_collections c ON c.id = i.collection_id
              JOIN dav_accounts a ON a.id = c.account_id
         WHERE c.kind = 'calendar' AND c.enabled = 1 AND a.active = 1 AND i.start_at IS NOT NULL
           AND (i.pending IS NULL OR i.pending <> 'delete')
           AND (i.recurring = 1 OR (i.start_at < ?2 + 86400 AND i.end_at > ?1 - 86400))",
    )?;
    let rows: Vec<(i64, i64, String, bool, bool)> = st
        .query_map(params![from, to], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let mut out = Vec::new();
    for (id, cid, raw, conflict, pending) in rows {
        let Ok(e) = ical::event(&raw) else { continue };
        let (occ, partial) = ical::occurrences(&e, from, to, local);
        for o in occ {
            out.push(EventOccurrence {
                item_id: id,
                collection_id: cid,
                title: o.summary.unwrap_or_else(|| e.summary.clone()),
                location: o.location.unwrap_or_else(|| e.location.clone()),
                start: o.start,
                end: o.end,
                all_day: e.all_day(),
                recurring: e.recurring(),
                partial,
                conflict,
                pending,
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
    /// Lokale Änderung wartet auf den Server.
    pub pending: bool,
}

/// Kontakte aller eingeschalteten Adressbücher, nach Name sortiert.
pub fn contacts(conn: &Connection) -> Result<Vec<ContactRow>> {
    let mut st = conn.prepare(
        "SELECT i.id, i.collection_id, i.title, i.subtitle, i.conflict_raw IS NOT NULL,
                i.pending IS NOT NULL
         FROM dav_items i JOIN dav_collections c ON c.id = i.collection_id
              JOIN dav_accounts a ON a.id = c.account_id
         WHERE c.kind = 'addressbook' AND c.enabled = 1 AND a.active = 1
           AND (i.pending IS NULL OR i.pending <> 'delete')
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
                pending: r.get(5)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

/// Anstehende Erinnerung.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reminder {
    /// Zeitpunkt der Erinnerung (Sekunden seit 1970).
    pub at: i64,
    /// Beginn des Termins.
    pub start: i64,
    pub item_id: i64,
    pub title: String,
    pub calendar: String,
}

/// Erinnerungen mit Zeitpunkt in `[from, to)` aus eingeschalteten
/// Kalendern. Termine ohne eigene Erinnerung erhalten `default_minutes`
/// vor Beginn (nicht bei ganztägigen Terminen). Vorgemerkt gelöschte
/// Termine erinnern nicht.
pub fn reminders(
    conn: &Connection,
    from: i64,
    to: i64,
    default_minutes: Option<u32>,
    local: &TimeZone,
) -> Result<Vec<Reminder>> {
    // Erinnerungen liegen höchstens einige Tage vor Beginn: Termine bis zu
    // 8 Tage nach `to` und ab 1 Tag vor `from` betrachten.
    let lo = from - 86_400;
    let hi = to + 8 * 86_400;
    let mut st = conn.prepare(
        "SELECT i.id, i.raw, c.name
         FROM dav_items i JOIN dav_collections c ON c.id = i.collection_id
              JOIN dav_accounts a ON a.id = c.account_id
         WHERE c.kind = 'calendar' AND c.enabled = 1 AND a.active = 1 AND i.start_at IS NOT NULL
           AND (i.pending IS NULL OR i.pending <> 'delete')
           AND (i.recurring = 1 OR (i.start_at < ?2 AND i.end_at > ?1 - 86400))",
    )?;
    let rows: Vec<(i64, String, String)> = st
        .query_map(params![lo, hi], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut out = Vec::new();
    for (id, raw, calendar) in rows {
        let Ok(e) = ical::event(&raw) else { continue };
        let mut triggers = ical::alarms(&raw);
        // „Keine Erinnerung“ (ACTION:NONE): auch keine Standard-Erinnerung.
        if triggers.is_empty() && ical::alarm_disabled(&raw) {
            continue;
        }
        if triggers.is_empty() {
            match default_minutes {
                Some(m) if !e.all_day() => {
                    triggers.push(ical::Trigger::Start(-(i64::from(m) * 60)))
                }
                _ => continue,
            }
        }
        let (occ, _) = ical::occurrences(&e, lo, hi, local);
        for o in occ {
            for t in &triggers {
                let at = match t {
                    ical::Trigger::Start(d) => o.start + d,
                    ical::Trigger::End(d) => o.end + d,
                    // Feste Zeitpunkte nur beim ersten Vorkommen.
                    ical::Trigger::At(a) if !e.recurring() => *a,
                    ical::Trigger::At(_) => continue,
                };
                if at >= from && at < to {
                    out.push(Reminder {
                        at,
                        start: o.start,
                        item_id: id,
                        title: e.summary.clone(),
                        calendar: calendar.clone(),
                    });
                }
            }
        }
        if out.len() > 5_000 {
            break;
        }
    }
    out.sort_by_key(|r| (r.at, r.item_id));
    out.dedup_by_key(|r| (r.at, r.item_id, r.start));
    Ok(out)
}

// ---------------------------------------------------------------------------
// Kalender und Adressbuch nur auf diesem Gerät

/// Adressen der lokalen Sammlungen (keine Server-URL).
pub const LOCAL_CALENDAR_HREF: &str = "local:calendar/";
pub const LOCAL_ADDRESSBOOK_HREF: &str = "local:addressbook/";

/// Ob Kalender und Adressbuch nur auf diesem Gerät eingeschaltet sind.
pub fn local_active(conn: &Connection) -> Result<bool> {
    Ok(conn
        .query_row("SELECT active FROM dav_accounts WHERE local = 1", [], |r| {
            r.get(0)
        })
        .optional()?
        .unwrap_or(false))
}

/// Schaltet Kalender und Adressbuch nur auf diesem Gerät ein oder aus.
/// Beim ersten Einschalten werden beide angelegt. Ausschalten blendet sie
/// nur aus; Termine und Kontakte bleiben im Tresor.
pub fn set_local(conn: &mut Connection, on: bool) -> Result<()> {
    let tx = conn.transaction()?;
    let id: Option<String> = tx
        .query_row("SELECT id FROM dav_accounts WHERE local = 1", [], |r| {
            r.get(0)
        })
        .optional()?;
    match id {
        Some(id) => {
            tx.execute(
                "UPDATE dav_accounts SET active = ?2 WHERE id = ?1",
                params![id, on],
            )?;
        }
        None if on => {
            let id = crate::account::new_id();
            tx.execute(
                "INSERT INTO dav_accounts (id, name, url, username, local, active)
                 VALUES (?1, 'Auf diesem Gerät', 'local:', '', 1, 1)",
                [&id],
            )?;
            tx.execute(
                "INSERT INTO dav_collections (account_id, kind, href, name)
                 VALUES (?1, 'calendar', ?2, 'Kalender (nur auf diesem Gerät)'),
                        (?1, 'addressbook', ?3, 'Adressbuch (nur auf diesem Gerät)')",
                params![id, LOCAL_CALENDAR_HREF, LOCAL_ADDRESSBOOK_HREF],
            )?;
        }
        None => {}
    }
    tx.commit()?;
    Ok(())
}

fn require_local(coll: &Collection) -> Result<()> {
    if coll.local {
        Ok(())
    } else {
        Err(Error::InvalidInput("Sammlung liegt auf einem Server"))
    }
}

/// Neuer Eintrag in einer lokalen Sammlung (sofort gültig, nichts vorgemerkt).
pub fn local_store_new(conn: &Connection, coll: &Collection, uid: &str, raw: &str) -> Result<i64> {
    coll.require_writable()?;

    require_local(coll)?;
    let ext = match coll.kind {
        CollectionKind::Calendar => "ics",
        CollectionKind::Addressbook => "vcf",
    };
    upsert_item(conn, coll, &format!("{}{uid}.{ext}", coll.href), None, raw)
}

/// Geänderte Fassung eines lokalen Eintrags.
pub fn local_store_update(conn: &Connection, item: &Item, raw: &str) -> Result<()> {
    item.collection.require_writable()?;

    require_local(&item.collection)?;
    if raw.len() > ical::MAX_OBJECT {
        return Err(Error::MessageTooLarge);
    }
    mark_synced(conn, item, raw, None)
}

/// Lokalen Eintrag löschen.
pub fn local_store_delete(conn: &Connection, item: &Item) -> Result<()> {
    item.collection.require_writable()?;

    require_local(&item.collection)?;
    delete_item(conn, item.id)
}

// ---------------------------------------------------------------------------
// Dubletten und Wiedererkennung

/// Vorhandener Kontakt mit derselben E-Mail-Adresse.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContactMatch {
    pub id: i64,
    pub collection_id: i64,
    pub name: String,
    /// Name des Adressbuchs.
    pub collection: String,
}

/// E-Mail-Adresse für Vergleiche: getrimmt, klein geschrieben, ohne `mailto:`.
pub fn normalize_email(s: &str) -> String {
    let s = s.trim();
    let s = s
        .get(..7)
        .filter(|p| p.eq_ignore_ascii_case("mailto:"))
        .map_or(s, |_| &s[7..]);
    s.trim().to_lowercase()
}

/// Kontakte (alle eingeblendeten Adressbücher), die diese E-Mail-Adresse
/// enthalten. Vorgemerkt gelöschte zählen nicht.
pub fn contacts_with_email(conn: &Connection, email: &str) -> Result<Vec<ContactMatch>> {
    let email = normalize_email(email);
    if email.is_empty() || email.len() > 254 || !email.contains('@') {
        return Err(Error::InvalidInput("E-Mail-Adresse ist ungültig"));
    }
    // Vorauswahl über den Rohtext, dann genauer Vergleich je Adresse.
    let mut st = conn.prepare(
        "SELECT i.id, i.collection_id, i.raw, c.name
         FROM dav_items i JOIN dav_collections c ON c.id = i.collection_id
              JOIN dav_accounts a ON a.id = c.account_id
         WHERE c.kind = 'addressbook' AND a.active = 1
           AND (i.pending IS NULL OR i.pending <> 'delete')
           AND instr(lower(i.raw), ?1) > 0
         ORDER BY i.id",
    )?;
    let rows: Vec<(i64, i64, String, String)> = st
        .query_map([&email], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows
        .into_iter()
        .filter_map(|(id, cid, raw, coll)| {
            let c = ical::contact(&raw).ok()?;
            let hit = c.emails.iter().any(|e| normalize_email(&e.value) == email);
            hit.then_some(ContactMatch {
                id,
                collection_id: cid,
                name: c.full_name,
                collection: coll,
            })
        })
        .collect())
}

/// Termin mit dieser UID, schon in einem Kalender.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EventMatch {
    pub id: i64,
    pub collection_id: i64,
    /// Name des Kalenders.
    pub collection: String,
}

/// Termine mit der UID `uid` in eingeblendeten Kalendern.
pub fn events_with_uid(conn: &Connection, uid: &str) -> Result<Vec<EventMatch>> {
    if uid.is_empty() {
        return Ok(Vec::new());
    }
    let mut st = conn.prepare(
        "SELECT i.id, i.collection_id, i.raw, c.name
         FROM dav_items i JOIN dav_collections c ON c.id = i.collection_id
              JOIN dav_accounts a ON a.id = c.account_id
         WHERE c.kind = 'calendar' AND a.active = 1
           AND (i.pending IS NULL OR i.pending <> 'delete')
           AND instr(i.raw, ?1) > 0
         ORDER BY i.id",
    )?;
    let rows: Vec<(i64, i64, String, String)> = st
        .query_map([uid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows
        .into_iter()
        .filter(|(_, _, raw, _)| ical::event(raw).is_ok_and(|e| e.uid == uid))
        .map(|(id, collection_id, _, collection)| EventMatch {
            id,
            collection_id,
            collection,
        })
        .collect())
}

// ---------------------------------------------------------------------------
// Kalender für Einladungen (je Mailkonto)

fn invite_key(account_id: &str) -> String {
    format!("invite_calendar:{account_id}")
}

/// Kalender, in dem angenommene Einladungen an dieses Mailkonto landen.
/// `None`, wenn keiner gewählt ist oder der gewählte nicht mehr besteht.
pub fn invite_calendar(conn: &Connection, account_id: &str) -> Result<Option<i64>> {
    let v: Option<String> = conn
        .query_row(
            "SELECT value FROM settings WHERE key = ?1",
            [invite_key(account_id)],
            |r| r.get(0),
        )
        .optional()?;
    let Some(id) = v.and_then(|v| v.parse::<i64>().ok()) else {
        return Ok(None);
    };
    let ok: bool = conn.query_row(
        "SELECT count(*) > 0 FROM dav_collections c JOIN dav_accounts a ON a.id = c.account_id
             WHERE c.id = ?1 AND c.kind = 'calendar' AND a.active = 1",
        [id],
        |r| r.get(0),
    )?;
    Ok(ok.then_some(id))
}

/// Wählt den Kalender für Einladungen (`None`: jedes Mal fragen).
pub fn set_invite_calendar(conn: &Connection, account_id: &str, id: Option<i64>) -> Result<()> {
    crate::account::get(conn, account_id)?;
    match id {
        None => {
            conn.execute(
                "DELETE FROM settings WHERE key = ?1",
                [invite_key(account_id)],
            )?;
        }
        Some(id) => {
            let coll = collection(conn, id)?;
            if coll.kind != CollectionKind::Calendar {
                return Err(Error::InvalidInput("Kein Kalender"));
            }
            coll.require_writable()?;
            conn.execute(
                "INSERT INTO settings (key, value) VALUES (?1, ?2)
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                params![invite_key(account_id), id.to_string()],
            )?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Adressvorschläge beim Schreiben

/// Vorschlag aus den Kontakten.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AddressSuggestion {
    pub name: String,
    pub email: String,
}

/// Höchstzahl Vorschläge.
pub const MAX_SUGGESTIONS: usize = 10;

/// Kontakte, deren Name oder Adresse `query` enthält (Groß-/Kleinschreibung
/// egal). Treffer am Wortanfang zuerst. Nur eingeblendete Adressbücher.
pub fn suggest_addresses(conn: &Connection, query: &str) -> Result<Vec<AddressSuggestion>> {
    let q = query.trim().to_lowercase();
    if q.is_empty() || q.chars().count() > 100 || crate::account::has_control(&q) {
        return Ok(Vec::new());
    }
    let mut st = conn.prepare(
        "SELECT i.raw FROM dav_items i JOIN dav_collections c ON c.id = i.collection_id
              JOIN dav_accounts a ON a.id = c.account_id
         WHERE c.kind = 'addressbook' AND c.enabled = 1 AND a.active = 1
           AND (i.pending IS NULL OR i.pending <> 'delete')
           AND instr(lower(i.raw), ?1) > 0
         LIMIT 500",
    )?;
    let raws: Vec<String> = st
        .query_map([&q], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut hits: Vec<(u8, AddressSuggestion)> = Vec::new();
    for raw in raws {
        let Ok(c) = ical::contact(&raw) else { continue };
        let name_l = c.full_name.to_lowercase();
        for e in &c.emails {
            let email = normalize_email(&e.value);
            if email.is_empty() || !email.contains('@') {
                continue;
            }
            let rank = if email.starts_with(&q)
                || name_l.starts_with(&q)
                || name_l.split_whitespace().any(|w| w.starts_with(&q))
            {
                0
            } else if email.contains(&q) || name_l.contains(&q) {
                1
            } else {
                continue;
            };
            if hits.iter().any(|(_, h)| h.email == email) {
                continue;
            }
            hits.push((
                rank,
                AddressSuggestion {
                    name: c.full_name.clone(),
                    email,
                },
            ));
        }
    }
    hits.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.name.to_lowercase().cmp(&b.1.name.to_lowercase()))
    });
    Ok(hits
        .into_iter()
        .take(MAX_SUGGESTIONS)
        .map(|(_, h)| h)
        .collect())
}
