//! Ablage von Ordnern und Nachrichten in der Tresor-Datenbank.
//!
//! Kontotrennung: Jede Abfrage nennt das Konto. Ein Objekt aus Konto B ist
//! über Konto A nicht erreichbar (`NotFound`). Das Schema erzwingt zusätzlich,
//! dass Nachricht und Ordner zum selben Konto gehören.

use std::sync::Arc;

use rusqlite::{Connection, OptionalExtension, params};

use crate::error::{Error, Result};

/// Zugriff auf die Datenbank, gebunden an eine Tresor-Sitzung.
pub trait Db: Send + Sync {
    fn run<R>(&self, f: impl FnOnce(&mut Connection) -> Result<R>) -> Result<R>;
}

/// Datenbankzugriff über den Tresor. Nach einer Sperre (auch nach erneutem
/// Entsperren) wird jeder weitere Zugriff mit `Cancelled` abgewiesen.
#[derive(Clone)]
pub struct VaultDb {
    vault: Arc<tresor::Vault>,
    session: u64,
}

impl VaultDb {
    /// `None`, wenn der Tresor gesperrt ist.
    pub fn new(vault: Arc<tresor::Vault>) -> Option<VaultDb> {
        let session = vault.current_session()?;
        Some(VaultDb { vault, session })
    }

    /// Sitzung, an die dieser Zugriff gebunden ist.
    pub fn session(&self) -> u64 {
        self.session
    }

    /// Gilt die Sitzung noch? Nach einer Sperre nie wieder, auch nicht nach
    /// erneutem Entsperren (#178). Vor jeder Rückgabe von Klartext, der
    /// außerhalb von [`Db::run`] entstand (Entschlüsselung, Netz).
    pub fn check(&self) -> Result<()> {
        if self.vault.is_current_session(self.session) {
            Ok(())
        } else {
            Err(Error::Cancelled)
        }
    }
}

impl Db for VaultDb {
    fn run<R>(&self, f: impl FnOnce(&mut Connection) -> Result<R>) -> Result<R> {
        let session = self.session;
        match self.vault.with_conn(|c, g| {
            if g.session() != session {
                return Err(tresor::Error::Locked);
            }
            Ok(f(c))
        }) {
            Ok(r) => r,
            Err(tresor::Error::Database(e)) => Err(Error::Database(e)),
            Err(_) => Err(Error::Cancelled),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpecialUse {
    Inbox,
    Sent,
    Drafts,
    Trash,
    Junk,
    Archive,
}

impl SpecialUse {
    pub fn as_str(self) -> &'static str {
        match self {
            SpecialUse::Inbox => "inbox",
            SpecialUse::Sent => "sent",
            SpecialUse::Drafts => "drafts",
            SpecialUse::Trash => "trash",
            SpecialUse::Junk => "junk",
            SpecialUse::Archive => "archive",
        }
    }
}

/// Ordner, wie der Server ihn meldet.
#[derive(Clone, Debug)]
pub struct RemoteFolder {
    pub name: String,
    pub delimiter: Option<String>,
    pub special_use: Option<SpecialUse>,
    pub selectable: bool,
}

#[derive(Clone, Debug)]
pub struct LocalFolder {
    pub id: i64,
    pub name: String,
    pub selectable: bool,
    pub uidvalidity: Option<u32>,
}

/// Neue Nachricht aus dem Abgleich.
#[derive(Clone, Debug)]
pub struct NewMessage {
    pub uid: u32,
    pub flags: String,
    pub size: u32,
    pub internal_date: Option<i64>,
    pub raw: Option<Vec<u8>>,
    /// Kopfzeilen, falls `raw` wegen der Größe fehlt.
    pub header: Option<Vec<u8>>,
}

/// Ordner abgleichen: neue anlegen, Attribute aktualisieren, nicht mehr
/// vorhandene samt Nachrichten entfernen.
pub fn sync_folders(conn: &mut Connection, account: &str, remote: &[RemoteFolder]) -> Result<()> {
    let tx = conn.transaction()?;
    for f in remote {
        tx.execute(
            "INSERT INTO folders (account_id, name, delimiter, special_use, selectable)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(account_id, name) DO UPDATE SET
                 delimiter = excluded.delimiter,
                 special_use = excluded.special_use,
                 selectable = excluded.selectable",
            params![
                account,
                f.name,
                f.delimiter,
                f.special_use.map(SpecialUse::as_str),
                f.selectable
            ],
        )?;
    }
    let names: Vec<&str> = remote.iter().map(|f| f.name.as_str()).collect();
    let local: Vec<(i64, String)> = {
        let mut st = tx.prepare("SELECT id, name FROM folders WHERE account_id = ?1")?;
        st.query_map([account], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?
    };
    for (id, name) in local {
        if !names.contains(&name.as_str()) {
            tx.execute(
                "DELETE FROM folders WHERE id = ?1 AND account_id = ?2",
                params![id, account],
            )?;
        }
    }
    tx.commit()?;
    Ok(())
}

pub fn local_folders(conn: &Connection, account: &str) -> Result<Vec<LocalFolder>> {
    let mut st = conn.prepare(
        "SELECT id, name, selectable, uidvalidity FROM folders WHERE account_id = ?1 ORDER BY id",
    )?;
    let rows = st.query_map([account], |r| {
        Ok(LocalFolder {
            id: r.get(0)?,
            name: r.get(1)?,
            selectable: r.get(2)?,
            uidvalidity: r.get(3)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Gespeicherte UIDVALIDITY eines Ordners (`None`: noch nie abgeglichen).
pub fn folder_uidvalidity(conn: &Connection, account: &str, folder: i64) -> Result<Option<u32>> {
    let v: Option<Option<u32>> = conn
        .query_row(
            "SELECT uidvalidity FROM folders WHERE id = ?1 AND account_id = ?2",
            params![folder, account],
            |r| r.get(0),
        )
        .optional()?;
    v.ok_or(Error::NotFound)
}

/// Setzt UIDVALIDITY. Hat sie sich geändert, werden alle lokalen Nachrichten
/// des Ordners verworfen (die UIDs gelten nicht mehr). Gibt zurück, ob
/// zurückgesetzt wurde.
pub fn set_uidvalidity(
    conn: &mut Connection,
    account: &str,
    folder: i64,
    uidvalidity: u32,
) -> Result<bool> {
    let tx = conn.transaction()?;
    let current: Option<Option<u32>> = tx
        .query_row(
            "SELECT uidvalidity FROM folders WHERE id = ?1 AND account_id = ?2",
            params![folder, account],
            |r| r.get(0),
        )
        .optional()?;
    let current = current.ok_or(Error::NotFound)?;
    let reset = current.is_some_and(|v| v != uidvalidity);
    if reset {
        tx.execute(
            "DELETE FROM messages WHERE folder_id = ?1 AND account_id = ?2",
            params![folder, account],
        )?;
        // CONDSTORE-Stand gilt nur für die alte UIDVALIDITY.
        tx.execute(
            "UPDATE folders SET highest_modseq = NULL WHERE id = ?1 AND account_id = ?2",
            params![folder, account],
        )?;
    }
    tx.execute(
        "UPDATE folders SET uidvalidity = ?3 WHERE id = ?1 AND account_id = ?2",
        params![folder, account, uidvalidity],
    )?;
    tx.commit()?;
    Ok(reset)
}

pub fn local_uids(conn: &Connection, account: &str, folder: i64) -> Result<Vec<u32>> {
    let mut st =
        conn.prepare("SELECT uid FROM messages WHERE folder_id = ?1 AND account_id = ?2")?;
    let rows = st.query_map(params![folder, account], |r| r.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Prüft, dass der Ordner noch dieselbe UIDVALIDITY hat. Sonst gehören die
/// Ergebnisse zu einem alten Stand und werden verworfen.
fn check_uidvalidity(conn: &Connection, account: &str, folder: i64, expected: u32) -> Result<()> {
    let v: Option<Option<u32>> = conn
        .query_row(
            "SELECT uidvalidity FROM folders WHERE id = ?1 AND account_id = ?2",
            params![folder, account],
            |r| r.get(0),
        )
        .optional()?;
    match v {
        Some(Some(v)) if v == expected => Ok(()),
        Some(_) => Err(Error::UidValidityChanged),
        None => Err(Error::NotFound),
    }
}

pub fn delete_uids(
    conn: &mut Connection,
    account: &str,
    folder: i64,
    uidvalidity: u32,
    uids: &[u32],
) -> Result<usize> {
    let tx = conn.transaction()?;
    check_uidvalidity(&tx, account, folder, uidvalidity)?;
    let mut n = 0;
    for uid in uids {
        n += tx.execute(
            "DELETE FROM messages WHERE folder_id = ?1 AND account_id = ?2 AND uid = ?3",
            params![folder, account, uid],
        )?;
    }
    tx.commit()?;
    Ok(n)
}

pub fn insert_messages(
    conn: &mut Connection,
    account: &str,
    folder: i64,
    uidvalidity: u32,
    msgs: Vec<NewMessage>,
) -> Result<usize> {
    let tx = conn.transaction()?;
    check_uidvalidity(&tx, account, folder, uidvalidity)?;
    let mut n = 0;
    for m in msgs {
        let (summary, state) = match (&m.raw, &m.header) {
            (Some(raw), _) => match crate::mime::summarize(raw) {
                Ok(s) => (s, "ok"),
                Err(_) => (Default::default(), "unparsable"),
            },
            (None, Some(h)) => (crate::mime::summarize(h).unwrap_or_default(), "too_large"),
            (None, None) => (Default::default(), "too_large"),
        };
        let added = tx.execute(
            "INSERT OR IGNORE INTO messages
                 (account_id, folder_id, uid, flags, size, internal_date, date, subject,
                  from_addr, to_addrs, message_id, has_attachments, raw, state, preview, encrypted)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
            params![
                account,
                folder,
                m.uid,
                m.flags,
                m.size,
                m.internal_date,
                summary.date.or(m.internal_date),
                summary.subject,
                summary.from,
                summary.to,
                summary.message_id,
                summary.has_attachments,
                m.raw,
                state,
                summary.preview,
                summary.encrypted
            ],
        )?;
        if added == 1 {
            let rowid = tx.last_insert_rowid();
            // Reaktion (#165) an der Originalnachricht vermerken.
            if let Some(r) = &summary.reaction {
                crate::reactions::record_incoming(
                    &tx,
                    account,
                    rowid,
                    r,
                    summary.date.or(m.internal_date),
                )?;
            }
            // Suchindex in derselben Transaktion (nie für verschlüsselte Inhalte).
            crate::search::index_message(
                &tx,
                rowid,
                &summary.subject,
                &summary.from,
                &summary.to,
                &summary.search_text,
                summary.encrypted,
            )?;
        }
        n += added;
    }
    tx.commit()?;
    Ok(n)
}

pub fn update_flags(
    conn: &mut Connection,
    account: &str,
    folder: i64,
    uidvalidity: u32,
    flags: &[(u32, String)],
) -> Result<()> {
    let tx = conn.transaction()?;
    check_uidvalidity(&tx, account, folder, uidvalidity)?;
    for (uid, f) in flags {
        tx.execute(
            // Lokal vorgemerkte Markierungen nicht überschreiben.
            "UPDATE messages SET flags = ?4 WHERE folder_id = ?1 AND account_id = ?2 AND uid = ?3 AND flags <> ?4
               AND seen_pending = 0 AND flags_pending IS NULL",
            params![folder, account, uid, f],
        )?;
    }
    tx.commit()?;
    Ok(())
}

/// Letzter bekannter HIGHESTMODSEQ eines Ordners (CONDSTORE, RFC 7162).
pub fn folder_modseq(conn: &Connection, account: &str, folder: i64) -> Result<Option<u64>> {
    Ok(conn
        .query_row(
            "SELECT highest_modseq FROM folders WHERE id = ?1 AND account_id = ?2",
            params![folder, account],
            |r| r.get::<_, Option<i64>>(0),
        )
        .optional()?
        .flatten()
        .and_then(|v| u64::try_from(v).ok()))
}

pub fn set_folder_modseq(
    conn: &Connection,
    account: &str,
    folder: i64,
    modseq: Option<u64>,
) -> Result<()> {
    let v = modseq.and_then(|m| i64::try_from(m).ok());
    conn.execute(
        "UPDATE folders SET highest_modseq = ?3 WHERE id = ?1 AND account_id = ?2",
        params![folder, account, v],
    )?;
    Ok(())
}

pub fn set_uidnext(
    conn: &Connection,
    account: &str,
    folder: i64,
    uidnext: Option<u32>,
) -> Result<()> {
    conn.execute(
        "UPDATE folders SET uidnext = ?3 WHERE id = ?1 AND account_id = ?2",
        params![folder, account, uidnext],
    )?;
    Ok(())
}

// ----------------------------------------------------------- Einstellungen

/// Einstellung aus dem Tresor (Schlüssel/Wert). Für Oberflächenzustand, der
/// zu den Maildaten gehört (z. B. zuletzt gewählte Nachricht).
pub fn get_setting(conn: &Connection, key: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
            r.get(0)
        })
        .optional()?)
}

pub fn set_setting(conn: &Connection, key: &str, value: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO settings(key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}

// ----------------------------------------------------------- Lesezugriffe

#[derive(Clone, Debug, serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FolderView {
    pub id: i64,
    pub name: String,
    /// Hierarchie-Trenner des Servers (z. B. "/" oder "."), für Unterordner.
    pub delimiter: Option<String>,
    pub display_name: String,
    pub special_use: Option<String>,
    pub selectable: bool,
    pub total: i64,
    pub unread: i64,
}

pub fn list_folders(conn: &Connection, account: &str) -> Result<Vec<FolderView>> {
    let mut st = conn.prepare(
        "SELECT f.id, f.name, f.special_use, f.selectable, f.delimiter,
                (SELECT count(*) FROM messages m WHERE m.folder_id = f.id AND m.account_id = f.account_id),
                (SELECT count(*) FROM messages m WHERE m.folder_id = f.id AND m.account_id = f.account_id
                                                   AND instr(m.flags, '\\Seen') = 0)
         FROM folders f WHERE f.account_id = ?1
         ORDER BY CASE f.special_use WHEN 'inbox' THEN 0 WHEN 'drafts' THEN 1 WHEN 'sent' THEN 2
                  WHEN 'archive' THEN 3 WHEN 'junk' THEN 4 WHEN 'trash' THEN 5 ELSE 6 END, f.name",
    )?;
    let rows = st.query_map([account], |r| {
        let name: String = r.get(1)?;
        Ok(FolderView {
            id: r.get(0)?,
            display_name: crate::mime::clean_header(&decode_mutf7(&name)),
            name,
            special_use: r.get(2)?,
            selectable: r.get(3)?,
            delimiter: r.get(4)?,
            total: r.get(5)?,
            unread: r.get(6)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

#[derive(Clone, Debug, serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MessageRow {
    pub id: i64,
    pub subject: String,
    pub from: String,
    pub date: Option<i64>,
    pub seen: bool,
    pub flagged: bool,
    pub answered: bool,
    /// Weitergeleitet (`$Forwarded`, #152).
    pub forwarded: bool,
    pub has_attachments: bool,
    pub size: i64,
    pub state: String,
    /// Einzeilige Vorschau; leer bei verschlüsselten Nachrichten.
    pub preview: String,
    pub encrypted: bool,
    /// Labels (Schlüsselwörter des Servers, ohne System-Schlüsselwörter).
    pub labels: Vec<String>,
}

/// Höchstzahl an Vorschauen, die je Listenabruf nachberechnet werden.
const PREVIEW_BACKFILL: u32 = 200;

/// Berechnet fehlende Vorschauen (ältere Nachrichten) für einen Ordner.
fn backfill_previews(conn: &Connection, account: &str, folder: i64) -> Result<()> {
    let pending: Vec<(i64, Vec<u8>)> = {
        let mut st = conn.prepare(
            "SELECT id, raw FROM messages WHERE folder_id = ?1 AND account_id = ?2
             AND preview IS NULL AND raw IS NOT NULL LIMIT ?3",
        )?;
        st.query_map(params![folder, account, PREVIEW_BACKFILL], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?
        .collect::<rusqlite::Result<_>>()?
    };
    for (id, raw) in pending {
        let raw = zeroize::Zeroizing::new(raw);
        let (preview, encrypted) = crate::mime::summarize(&raw)
            .map(|s| (s.preview, s.encrypted))
            .unwrap_or_default();
        conn.execute(
            "UPDATE messages SET preview = ?3, encrypted = ?4 WHERE id = ?1 AND account_id = ?2",
            params![id, account, preview, encrypted],
        )?;
    }
    Ok(())
}

pub const MAX_PAGE: u32 = 500;

/// Höchstzahl an Nachrichten, deren Bezüge je Abruf nachberechnet werden.
pub const THREAD_BACKFILL: u32 = 2000;
/// Höchstzahl an Nachrichten je Ordner, die gruppiert werden.
pub const MAX_THREAD_MESSAGES: u32 = 20_000;

/// Konversationen eines Ordners: Zuordnung Nachricht → Wurzel (nur für
/// Nachrichten, deren Wurzel eine andere Nachricht ist).
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Threads {
    /// `(Nachricht, Wurzel)`.
    pub links: Vec<(i64, i64)>,
    /// Nachrichten, deren Bezüge noch nicht berechnet sind (nächster Abruf).
    pub pending: u32,
}

/// Bezüge für ältere Nachrichten nachberechnen (begrenzt); Nachrichten ohne
/// gespeicherten Inhalt erhalten keine.
fn backfill_threads(conn: &Connection, account: &str, folder: i64) -> Result<()> {
    let todo: Vec<(i64, Option<Vec<u8>>)> = {
        let mut st = conn.prepare(
            "SELECT id, substr(raw, 1, 65536) FROM messages
             WHERE folder_id = ?1 AND account_id = ?2 AND thread_refs IS NULL LIMIT ?3",
        )?;
        st.query_map(params![folder, account, THREAD_BACKFILL], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?
        .collect::<rusqlite::Result<_>>()?
    };
    for (id, head) in todo {
        let head = zeroize::Zeroizing::new(head.unwrap_or_default());
        let refs = crate::mime::thread_refs(&head).join(" ");
        conn.execute(
            "UPDATE messages SET thread_refs = ?3 WHERE id = ?1 AND account_id = ?2",
            params![id, account, refs],
        )?;
    }
    Ok(())
}

/// Konversationen eines Ordners über `References`/`In-Reply-To`. Die
/// Elternnachricht ist der jüngste Bezug, der im Ordner liegt; die Wurzel
/// folgt den Eltern (Zyklen werden abgebrochen). Ordner muss zum Konto
/// gehören.
pub fn threads(conn: &Connection, account: &str, folder: i64) -> Result<Threads> {
    let exists: Option<i64> = conn
        .query_row(
            "SELECT id FROM folders WHERE id = ?1 AND account_id = ?2",
            params![folder, account],
            |r| r.get(0),
        )
        .optional()?;
    exists.ok_or(Error::NotFound)?;
    backfill_threads(conn, account, folder)?;
    let pending: u32 = conn.query_row(
        "SELECT count(*) FROM messages WHERE folder_id = ?1 AND account_id = ?2
         AND thread_refs IS NULL",
        params![folder, account],
        |r| r.get(0),
    )?;
    let rows: Vec<(i64, Option<String>, Option<String>)> = {
        let mut st = conn.prepare(
            "SELECT id, message_id, thread_refs FROM messages
             WHERE folder_id = ?1 AND account_id = ?2
             ORDER BY date DESC, uid DESC LIMIT ?3",
        )?;
        st.query_map(params![folder, account, MAX_THREAD_MESSAGES], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?
        .collect::<rusqlite::Result<_>>()?
    };
    // Message-ID → Nachricht (bei Dubletten die älteste Zeile).
    let mut by_mid: std::collections::HashMap<String, i64> = std::collections::HashMap::new();
    for (id, mid, _) in &rows {
        if let Some(mid) = mid.as_deref().and_then(|m| {
            let m = m.trim();
            (!m.is_empty()).then(|| {
                if m.starts_with('<') {
                    m.to_owned()
                } else {
                    format!("<{m}>")
                }
            })
        }) {
            by_mid
                .entry(mid)
                .and_modify(|e| *e = (*e).min(*id))
                .or_insert(*id);
        }
    }
    let mut parent: std::collections::HashMap<i64, i64> = std::collections::HashMap::new();
    for (id, _, refs) in &rows {
        let p = refs
            .as_deref()
            .unwrap_or("")
            .split(' ')
            .rev()
            .filter_map(|r| by_mid.get(r))
            .find(|p| **p != *id);
        if let Some(p) = p {
            parent.insert(*id, *p);
        }
    }
    let mut links = Vec::new();
    for (id, _, _) in &rows {
        // Den Eltern folgen; bei einem Zyklus (fehlerhafte Kopfzeilen) gilt
        // die kleinste ID des Zyklus als Wurzel, damit alle Beteiligten
        // dieselbe Wurzel erhalten.
        let mut path = vec![*id];
        let mut root = *id;
        while let Some(p) = parent.get(&root) {
            if let Some(i) = path.iter().position(|x| x == p) {
                root = path[i..].iter().copied().min().unwrap_or(*p);
                break;
            }
            path.push(*p);
            root = *p;
        }
        if root != *id {
            links.push((*id, root));
        }
    }
    Ok(Threads { links, pending })
}

pub fn list_messages(
    conn: &Connection,
    account: &str,
    folder: i64,
    offset: u32,
    limit: u32,
) -> Result<Vec<MessageRow>> {
    // Ordner muss zum Konto gehören.
    let exists: Option<i64> = conn
        .query_row(
            "SELECT id FROM folders WHERE id = ?1 AND account_id = ?2",
            params![folder, account],
            |r| r.get(0),
        )
        .optional()?;
    exists.ok_or(Error::NotFound)?;
    backfill_previews(conn, account, folder)?;
    let mut st = conn.prepare(
        "SELECT id, subject, from_addr, date, flags, has_attachments, size, state,
                coalesce(preview, ''), encrypted
         FROM messages WHERE folder_id = ?1 AND account_id = ?2
         ORDER BY date DESC, uid DESC LIMIT ?3 OFFSET ?4",
    )?;
    let rows = st.query_map(params![folder, account, limit.min(MAX_PAGE), offset], |r| {
        let flags: String = r.get(4)?;
        Ok(MessageRow {
            id: r.get(0)?,
            subject: r.get(1)?,
            from: r.get(2)?,
            date: r.get(3)?,
            seen: flags.contains("\\Seen"),
            flagged: flags.contains("\\Flagged"),
            answered: flags.contains("\\Answered"),
            forwarded: flags.contains("$Forwarded"),
            has_attachments: r.get(5)?,
            size: r.get(6)?,
            state: r.get(7)?,
            preview: r.get(8)?,
            encrypted: r.get(9)?,
            labels: crate::labels::user_keywords(&flags),
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Zeile der gemeinsamen Posteingangsliste: Nachricht mit Konto und Ordner.
#[derive(Clone, Debug, serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UnifiedRow {
    #[serde(flatten)]
    pub row: MessageRow,
    pub account_id: String,
    pub folder_id: i64,
}

/// Posteingänge aller Konten in einer Liste, neueste zuerst (Feature 39).
pub fn list_unified_inbox(conn: &Connection, offset: u32, limit: u32) -> Result<Vec<UnifiedRow>> {
    let inboxes: Vec<(String, i64)> = {
        let mut st = conn.prepare(
            "SELECT account_id, id FROM folders WHERE special_use = 'inbox' AND selectable = 1",
        )?;
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?
    };
    for (account, folder) in &inboxes {
        backfill_previews(conn, account, *folder)?;
    }
    let mut st = conn.prepare(
        "SELECT m.id, m.subject, m.from_addr, m.date, m.flags, m.has_attachments, m.size, m.state,
                coalesce(m.preview, ''), m.encrypted, m.account_id, m.folder_id
         FROM messages m JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
         WHERE f.special_use = 'inbox' AND f.selectable = 1
         ORDER BY m.date DESC, m.id DESC LIMIT ?1 OFFSET ?2",
    )?;
    let rows = st.query_map(params![limit.min(MAX_PAGE), offset], |r| {
        let flags: String = r.get(4)?;
        Ok(UnifiedRow {
            row: MessageRow {
                id: r.get(0)?,
                subject: r.get(1)?,
                from: r.get(2)?,
                date: r.get(3)?,
                seen: flags.contains("\\Seen"),
                flagged: flags.contains("\\Flagged"),
                answered: flags.contains("\\Answered"),
                forwarded: flags.contains("$Forwarded"),
                has_attachments: r.get(5)?,
                size: r.get(6)?,
                state: r.get(7)?,
                preview: r.get(8)?,
                encrypted: r.get(9)?,
                labels: crate::labels::user_keywords(&flags),
            },
            account_id: r.get(10)?,
            folder_id: r.get(11)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Alle Nachrichten eines Ordners lokal als gelesen markieren und für den
/// Server vormerken (Feature 39). Gibt die Zahl geänderter Nachrichten
/// zurück; Ordner muss zum Konto gehören.
pub fn mark_folder_seen(conn: &Connection, account: &str, folder: i64) -> Result<usize> {
    let exists: Option<i64> = conn
        .query_row(
            "SELECT id FROM folders WHERE id = ?1 AND account_id = ?2",
            params![folder, account],
            |r| r.get(0),
        )
        .optional()?;
    exists.ok_or(Error::NotFound)?;
    let ids: Vec<i64> = {
        let mut st = conn.prepare(
            "SELECT id FROM messages WHERE folder_id = ?1 AND account_id = ?2
             AND instr(flags, '\\Seen') = 0",
        )?;
        st.query_map(params![folder, account], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?
    };
    let mut n = 0;
    for id in ids {
        if mark_seen(conn, account, id)? {
            n += 1;
        }
    }
    Ok(n)
}

/// Rohnachricht; nur über das eigene Konto erreichbar.
pub fn message_raw(conn: &Connection, account: &str, message: i64) -> Result<Option<Vec<u8>>> {
    conn.query_row(
        "SELECT raw FROM messages WHERE id = ?1 AND account_id = ?2",
        params![message, account],
        |r| r.get(0),
    )
    .optional()?
    .ok_or(Error::NotFound)
}

/// Dekodiert IMAP-Ordnernamen (modifiziertes UTF-7, RFC 3501 Abschn. 5.1.3).
/// Ungültige Folgen bleiben unverändert stehen.
pub fn decode_mutf7(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(start) = rest.find('&') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('-') else {
            out.push_str(&rest[start..]);
            return out;
        };
        let enc = &after[..end];
        if enc.is_empty() {
            out.push('&');
        } else if let Some(dec) = decode_b64_utf16(enc) {
            out.push_str(&dec);
        } else {
            out.push_str(&rest[start..start + 1 + end + 1]);
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

fn decode_b64_utf16(enc: &str) -> Option<String> {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+,";
    let mut bytes = Vec::new();
    let (mut acc, mut bits) = (0u32, 0);
    for c in enc.bytes() {
        let v = T.iter().position(|&t| t == c)? as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            bytes.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    if bytes.len() % 2 != 0 {
        return None;
    }
    let units: Vec<u16> = bytes
        .chunks(2)
        .map(|c| u16::from_be_bytes([c[0], c[1]]))
        .collect();
    String::from_utf16(&units).ok()
}

/// Stand des Posteingangs vor einem Abgleich: höchste Nachrichten-ID.
/// `None`, wenn der Posteingang noch nie abgeglichen wurde (erster Abgleich
/// meldet keine „neuen“ Nachrichten).
pub fn inbox_mark(conn: &Connection, account: &str) -> Result<Option<i64>> {
    let synced: Option<i64> = conn
        .query_row(
            "SELECT id FROM folders WHERE account_id = ?1 AND uidvalidity IS NOT NULL
               AND (special_use = 'inbox' OR upper(name) = 'INBOX')
             ORDER BY special_use = 'inbox' DESC LIMIT 1",
            [account],
            |r| r.get(0),
        )
        .optional()?;
    let Some(folder) = synced else {
        return Ok(None);
    };
    Ok(Some(conn.query_row(
        "SELECT coalesce(max(id), 0) FROM messages WHERE folder_id = ?1",
        [folder],
        |r| r.get(0),
    )?))
}

/// Neue, ungelesene Nachrichten im Posteingang seit `after` (Absender,
/// Betreff; neueste zuerst, höchstens `limit`) und ihre Gesamtzahl.
pub fn new_inbox_messages(
    conn: &Connection,
    account: &str,
    after: i64,
    limit: u32,
) -> Result<(i64, Vec<(String, String)>)> {
    let filter = "FROM messages m JOIN folders f ON f.id = m.folder_id
         WHERE m.account_id = ?1 AND m.id > ?2
           AND (f.special_use = 'inbox' OR upper(f.name) = 'INBOX')
           AND instr(m.flags, '\\Seen') = 0";
    let total: i64 = conn.query_row(
        &format!("SELECT count(*) {filter}"),
        params![account, after],
        |r| r.get(0),
    )?;
    let mut st = conn.prepare(&format!(
        "SELECT m.from_addr, m.subject {filter} ORDER BY m.date DESC, m.id DESC LIMIT ?3"
    ))?;
    let rows = st
        .query_map(params![account, after, limit], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok((total, rows))
}

/// Neue Nachrichten im Posteingang (ID größer `after`), die eine Antwort
/// auf eine Einladung enthalten können: mit Kalenderteil oder
/// verschlüsselt. Höchstens `limit`, älteste zuerst.
pub fn new_inbox_calendar_candidates(
    conn: &Connection,
    account: &str,
    after: i64,
    limit: u32,
) -> Result<Vec<i64>> {
    let mut st = conn.prepare(
        "SELECT m.id FROM messages m JOIN folders f ON f.id = m.folder_id
         WHERE m.account_id = ?1 AND m.id > ?2
           AND (f.special_use = 'inbox' OR upper(f.name) = 'INBOX')
           AND m.raw IS NOT NULL
           AND (m.encrypted = 1 OR instr(lower(CAST(m.raw AS TEXT)), 'text/calendar') > 0)
         ORDER BY m.id LIMIT ?3",
    )?;
    let ids = st
        .query_map(params![account, after, limit], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(ids)
}

/// Servername eines auswählbaren Ordners dieses Kontos.
pub fn selectable_folder_name(conn: &Connection, account: &str, folder: i64) -> Result<String> {
    conn.query_row(
        "SELECT name FROM folders WHERE id = ?1 AND account_id = ?2 AND selectable = 1",
        params![folder, account],
        |r| r.get(0),
    )
    .optional()?
    .ok_or(Error::NotFound)
}

/// Name des Posteingangs eines Kontos (für die Überwachung).
pub fn inbox_name(conn: &Connection, account: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT name FROM folders WHERE account_id = ?1
               AND (special_use = 'inbox' OR upper(name) = 'INBOX')
             ORDER BY special_use = 'inbox' DESC LIMIT 1",
            [account],
            |r| r.get(0),
        )
        .optional()?)
}

/// Nachricht lokal als gelesen markieren und für den Server vormerken.
/// `false`, wenn sie schon gelesen war. Konto wird mitgeprüft.
pub fn mark_seen(conn: &Connection, account: &str, id: i64) -> Result<bool> {
    let flags: String = conn
        .query_row(
            "SELECT flags FROM messages WHERE id = ?1 AND account_id = ?2",
            params![id, account],
            |r| r.get(0),
        )
        .optional()?
        .ok_or(Error::NotFound)?;
    if flags.split_whitespace().any(|f| f == "\\Seen") {
        return Ok(false);
    }
    let new = if flags.trim().is_empty() {
        "\\Seen".to_owned()
    } else {
        format!("{} \\Seen", flags.trim())
    };
    conn.execute(
        "UPDATE messages SET flags = ?3, seen_pending = 1 WHERE id = ?1 AND account_id = ?2",
        params![id, account, new],
    )?;
    Ok(true)
}

/// Vorgemerkte Gelesen-Markierungen eines Ordners (UIDs) mit UIDVALIDITY.
pub fn pending_seen(
    conn: &Connection,
    account: &str,
    folder: i64,
) -> Result<(Option<u32>, Vec<u32>)> {
    let uidvalidity: Option<u32> = conn
        .query_row(
            "SELECT uidvalidity FROM folders WHERE id = ?1 AND account_id = ?2",
            params![folder, account],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    let mut st = conn.prepare(
        "SELECT uid FROM messages WHERE folder_id = ?1 AND account_id = ?2 AND seen_pending = 1
         ORDER BY uid LIMIT 1000",
    )?;
    let uids = st
        .query_map(params![folder, account], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok((uidvalidity, uids))
}

/// Ordner mit vorgemerkten Gelesen-Markierungen.
pub fn folders_with_pending_seen(conn: &Connection, account: &str) -> Result<Vec<(i64, String)>> {
    let mut st = conn.prepare(
        "SELECT DISTINCT f.id, f.name FROM messages m JOIN folders f ON f.id = m.folder_id
         WHERE m.account_id = ?1 AND m.seen_pending = 1 AND f.selectable = 1",
    )?;
    Ok(st
        .query_map([account], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?)
}

/// Gelesen-Markierungen sind auf dem Server; Vormerkung löschen.
pub fn clear_seen_pending(
    conn: &Connection,
    account: &str,
    folder: i64,
    uids: &[u32],
) -> Result<()> {
    for uid in uids {
        conn.execute(
            "UPDATE messages SET seen_pending = 0 WHERE folder_id = ?1 AND account_id = ?2 AND uid = ?3",
            params![folder, account, uid],
        )?;
    }
    Ok(())
}

/// Vormerkungen eines Ordners verwerfen (UIDVALIDITY geändert: UIDs ungültig).
pub fn drop_seen_pending(conn: &Connection, account: &str, folder: i64) -> Result<()> {
    conn.execute(
        "UPDATE messages SET seen_pending = 0 WHERE folder_id = ?1 AND account_id = ?2",
        params![folder, account],
    )?;
    Ok(())
}

// ------------------------------------------- Beantwortet / Weitergeleitet

/// Setzt `\Answered` oder `$Forwarded` lokal und merkt die Markierung für
/// den Server vor (#152). Gibt das Konto der Nachricht zurück; `None`, wenn
/// die Nachricht nicht (mehr) existiert.
pub fn mark_flag(conn: &Connection, message_id: i64, flag: &str) -> Result<Option<String>> {
    if flag != "\\Answered" && flag != "$Forwarded" {
        return Err(Error::InvalidInput("Unbekannte Markierung"));
    }
    let row: Option<(String, String, Option<String>)> = conn
        .query_row(
            "SELECT account_id, flags, flags_pending FROM messages WHERE id = ?1",
            [message_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((account, flags, pending)) = row else {
        return Ok(None);
    };
    if flags.split_whitespace().any(|f| f == flag) {
        return Ok(Some(account));
    }
    let add = |s: &str| {
        let mut v: Vec<&str> = s.split_whitespace().collect();
        v.push(flag);
        v.sort_unstable();
        v.dedup();
        v.join(" ")
    };
    conn.execute(
        "UPDATE messages SET flags = ?2, flags_pending = ?3 WHERE id = ?1",
        params![
            message_id,
            add(&flags),
            add(pending.as_deref().unwrap_or(""))
        ],
    )?;
    Ok(Some(account))
}

/// Ordner mit vorgemerkten Markierungen (Beantwortet/Weitergeleitet).
pub fn folders_with_pending_flags(conn: &Connection, account: &str) -> Result<Vec<(i64, String)>> {
    let mut st = conn.prepare(
        "SELECT DISTINCT f.id, f.name FROM messages m JOIN folders f ON f.id = m.folder_id
         WHERE m.account_id = ?1 AND m.flags_pending IS NOT NULL AND f.selectable = 1",
    )?;
    Ok(st
        .query_map([account], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?)
}

/// UIDVALIDITY des Ordners und vorgemerkte Markierungen (UID, Markierungen).
pub type PendingFlags = (Option<u32>, Vec<(u32, String)>);

/// Vorgemerkte Markierungen eines Ordners (UID, Markierungen) mit UIDVALIDITY.
pub fn pending_flags(conn: &Connection, account: &str, folder: i64) -> Result<PendingFlags> {
    let uidvalidity: Option<u32> = conn
        .query_row(
            "SELECT uidvalidity FROM folders WHERE id = ?1 AND account_id = ?2",
            params![folder, account],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    let mut st = conn.prepare(
        "SELECT uid, flags_pending FROM messages
         WHERE folder_id = ?1 AND account_id = ?2 AND flags_pending IS NOT NULL
         ORDER BY uid LIMIT 1000",
    )?;
    let v = st
        .query_map(params![folder, account], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    Ok((uidvalidity, v))
}

/// Markierungen sind auf dem Server (oder dort nicht möglich): Vormerkung
/// löschen.
pub fn clear_flags_pending(
    conn: &Connection,
    account: &str,
    folder: i64,
    uids: &[u32],
) -> Result<()> {
    for uid in uids {
        conn.execute(
            "UPDATE messages SET flags_pending = NULL
             WHERE folder_id = ?1 AND account_id = ?2 AND uid = ?3",
            params![folder, account, uid],
        )?;
    }
    Ok(())
}

/// Vormerkungen eines Ordners verwerfen (UIDVALIDITY geändert).
pub fn drop_flags_pending(conn: &Connection, account: &str, folder: i64) -> Result<()> {
    conn.execute(
        "UPDATE messages SET flags_pending = NULL WHERE folder_id = ?1 AND account_id = ?2",
        params![folder, account],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mutf7() {
        assert_eq!(decode_mutf7("INBOX"), "INBOX");
        assert_eq!(decode_mutf7("Entw&APw-rfe"), "Entwürfe");
        assert_eq!(decode_mutf7("Gel&APY-scht"), "Gelöscht");
        assert_eq!(decode_mutf7("A&-B"), "A&B");
        assert_eq!(decode_mutf7("kaputt&"), "kaputt&");
        assert_eq!(decode_mutf7("&!!!-x"), "&!!!-x");
    }
}
