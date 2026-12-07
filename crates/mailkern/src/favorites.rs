//! Favoriten-Ordner und Kontofarben (Feature 39).
//!
//! - Favoriten: Ordner beliebiger Konten, die in der Seitenleiste oberhalb
//!   der Konten stehen. Gespeichert als geordnete Liste aus Konto und
//!   Ordner im Tresor (`settings`, Schlüssel `mail.favorites`), höchstens
//!   [`MAX_FAVORITES`]. Beim Lesen und Speichern werden Einträge ohne
//!   gültigen Ordner des Kontos verworfen (gelöschte Ordner oder Konten).
//! - Kontofarben: Schlüssel der Palette ([`crate::dav::store::COLOR_KEYS`])
//!   je Konto, nur auf diesem Gerät (Schlüssel `mail.account_colors`).

use std::collections::BTreeMap;

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::store;

const FAVORITES: &str = "mail.favorites";
const COLORS: &str = "mail.account_colors";
/// Höchstzahl Favoriten.
pub const MAX_FAVORITES: usize = 30;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Favorite {
    pub account_id: String,
    pub folder_id: i64,
}

fn folder_exists(conn: &Connection, f: &Favorite) -> Result<bool> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM folders WHERE id = ?1 AND account_id = ?2",
            params![f.folder_id, f.account_id],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

/// Gültige Favoriten in gespeicherter Reihenfolge.
pub fn list(conn: &Connection) -> Result<Vec<Favorite>> {
    let raw = store::get_setting(conn, FAVORITES)?;
    let all: Vec<Favorite> = raw
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_default();
    let mut out = Vec::new();
    for f in all {
        if out.len() < MAX_FAVORITES && !out.contains(&f) && folder_exists(conn, &f)? {
            out.push(f);
        }
    }
    Ok(out)
}

/// Speichert die Favoriten (Reihenfolge wie übergeben). Unbekannte Ordner
/// oder Ordner fremder Konten werden abgelehnt, Dubletten entfernt.
pub fn set(conn: &Connection, favorites: &[Favorite]) -> Result<Vec<Favorite>> {
    if favorites.len() > MAX_FAVORITES {
        return Err(Error::InvalidInput("Höchstens 30 Favoriten"));
    }
    let mut out: Vec<Favorite> = Vec::new();
    for f in favorites {
        if !folder_exists(conn, f)? {
            return Err(Error::NotFound);
        }
        if !out.contains(f) {
            out.push(f.clone());
        }
    }
    let json = serde_json::to_string(&out).map_err(|_| Error::Unparsable)?;
    store::set_setting(conn, FAVORITES, &json)?;
    Ok(out)
}

/// Gewählte Kontofarben (nur gültige Konten und Paletten-Schlüssel).
pub fn colors(conn: &Connection) -> Result<BTreeMap<String, String>> {
    let raw = store::get_setting(conn, COLORS)?;
    let map: BTreeMap<String, String> = raw
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_default();
    let mut out = BTreeMap::new();
    for (account, key) in map {
        let known: Option<i64> = conn
            .query_row("SELECT 1 FROM accounts WHERE id = ?1", [&account], |r| {
                r.get(0)
            })
            .optional()?;
        if known.is_some() && crate::dav::store::COLOR_KEYS.contains(&key.as_str()) {
            out.insert(account, key);
        }
    }
    Ok(out)
}

/// Farbe eines Kontos setzen (`None`: automatische Vorbelegung).
pub fn set_color(
    conn: &Connection,
    account: &str,
    key: Option<&str>,
) -> Result<BTreeMap<String, String>> {
    if let Some(k) = key
        && !crate::dav::store::COLOR_KEYS.contains(&k)
    {
        return Err(Error::InvalidInput("Farbe ist nicht in der Palette"));
    }
    let known: Option<i64> = conn
        .query_row("SELECT 1 FROM accounts WHERE id = ?1", [account], |r| {
            r.get(0)
        })
        .optional()?;
    known.ok_or(Error::NotFound)?;
    let mut map = colors(conn)?;
    match key {
        Some(k) => {
            map.insert(account.to_owned(), k.to_owned());
        }
        None => {
            map.remove(account);
        }
    }
    let json = serde_json::to_string(&map).map_err(|_| Error::Unparsable)?;
    store::set_setting(conn, COLORS, &json)?;
    Ok(map)
}
