//! Verschieben, Archivieren und Markieren von Nachrichten.
//!
//! - Verschieben nutzt denselben, geprüften Weg wie das Löschen in den
//!   Papierkorb (`remove::execute`: `UID MOVE`, sonst `UID COPY` +
//!   `\Deleted` + `UID EXPUNGE` mit UIDPLUS; nie ein einfaches `EXPUNGE`).
//! - Markieren setzt bzw. entfernt `\Flagged` oder `\Seen` per
//!   `UID STORE ±FLAGS.SILENT`; lokal erst nach Erfolg auf dem Server.
//! - Nachrichten und Ordner müssen zum Konto gehören; vor dem Verändern wird
//!   UIDVALIDITY geprüft (geänderte → nichts verändern).

use futures::TryStreamExt;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;

use crate::error::{Error, Result};
use crate::imap::ImapSession;
use crate::remove::{self, Plan};
use crate::store::Db;
use crate::sync::imap_err;

/// Verschiebeauftrag in den Ordner `target_id` desselben Kontos.
pub fn move_plan(
    conn: &Connection,
    account: &str,
    folder_id: i64,
    message_ids: &[i64],
    target_id: i64,
) -> Result<Plan> {
    if target_id == folder_id {
        return Err(Error::InvalidInput(
            "Die Nachricht liegt schon in diesem Ordner",
        ));
    }
    let target: String = conn
        .query_row(
            "SELECT name FROM folders WHERE id = ?1 AND account_id = ?2 AND selectable = 1",
            params![target_id, account],
            |r| r.get(0),
        )
        .optional()?
        .ok_or(Error::NotFound)?;
    // Endgültiges Löschen ist hier nie gemeint: Bestätigung „gegeben“, Ziel
    // wird danach immer gesetzt.
    let mut plan = remove::plan(conn, account, folder_id, message_ids, true)?;
    plan.trash = Some(target);
    Ok(plan)
}

/// Archivordner des Kontos (`\Archive`), falls vorhanden.
pub fn archive_folder(conn: &Connection, account: &str) -> Result<Option<i64>> {
    Ok(conn
        .query_row(
            "SELECT id FROM folders WHERE account_id = ?1 AND special_use = 'archive'
             AND selectable = 1 ORDER BY id LIMIT 1",
            [account],
            |r| r.get(0),
        )
        .optional()?)
}

/// Führt einen Verschiebeauftrag aus. Gibt die Anzahl zurück.
pub async fn execute_move<D: Db>(
    db: &D,
    session: &mut ImapSession,
    account: &str,
    plan: &Plan,
) -> Result<usize> {
    if plan.trash.is_none() {
        return Err(Error::InvalidInput("Kein Zielordner"));
    }
    Ok(match remove::execute(db, session, account, plan).await? {
        remove::Outcome::MovedToTrash(n) | remove::Outcome::Deleted(n) => n,
    })
}

/// Markierung, die der Nutzer setzen kann.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Flag {
    Flagged,
    Seen,
}

impl Flag {
    pub fn imap(self) -> &'static str {
        match self {
            Flag::Flagged => "\\Flagged",
            Flag::Seen => "\\Seen",
        }
    }
}

/// Setzt oder entfernt eine Markierung auf dem Server und danach lokal.
pub async fn set_flag<D: Db>(
    db: &D,
    session: &mut ImapSession,
    account: &str,
    folder_id: i64,
    message_ids: &[i64],
    flag: Flag,
    on: bool,
) -> Result<usize> {
    let plan = db.run(|c| remove::plan(c, account, folder_id, message_ids, true))?;
    let mbox = session.select(&plan.folder).await.map_err(imap_err)?;
    if mbox.uid_validity != Some(plan.uidvalidity) {
        return Err(Error::UidValidityChanged);
    }
    let set = plan
        .uids
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let want = |f: &async_imap::types::Flag<'_>| {
        matches!(
            (flag, f),
            (Flag::Flagged, async_imap::types::Flag::Flagged)
                | (Flag::Seen, async_imap::types::Flag::Seen)
        )
    };
    if !store_verified(session, &set, &plan.uids, flag.imap(), on, want).await? {
        return Err(Error::InvalidInput(
            "Der Server hat die Markierung nicht übernommen",
        ));
    }
    db.run(|c| {
        set_local_flag(
            c,
            account,
            folder_id,
            plan.uidvalidity,
            &plan.uids,
            flag,
            on,
        )
    })
}

/// Setzt (`on`) oder entfernt eine Markierung bzw. ein Schlüsselwort per
/// `UID STORE … .SILENT` und prüft danach mit `UID FETCH (UID FLAGS)`, ob
/// sie bei allen Nachrichten angekommen ist.
///
/// Warum nicht die Antwort auf STORE auswerten: Server melden dort nicht
/// zuverlässig (RFC 3501 6.4.6: nur „normally“; Dovecot z. B. nichts für
/// Nachrichten, deren Markierungen sich nicht ändern). Der eigene FETCH
/// zeigt den tatsächlichen Stand. `Ok(false)`: nicht
/// übernommen (dann lokal nichts ändern).
pub(crate) async fn store_verified(
    session: &mut ImapSession,
    set: &str,
    uids: &[u32],
    item: &str,
    on: bool,
    has: impl Fn(&async_imap::types::Flag<'_>) -> bool,
) -> Result<bool> {
    let op = if on { "+" } else { "-" };
    match session
        .uid_store(set, format!("{op}FLAGS.SILENT ({item})"))
        .await
    {
        Ok(stream) => {
            let _: Vec<async_imap::types::Fetch> = stream.try_collect().await.map_err(imap_err)?;
        }
        // Abgelehnt: nichts geändert.
        Err(async_imap::error::Error::No(_) | async_imap::error::Error::Bad(_)) => {
            return Ok(false);
        }
        Err(e) => return Err(imap_err(e)),
    }
    let fetched: Vec<async_imap::types::Fetch> = session
        .uid_fetch(set, "(UID FLAGS)")
        .await
        .map_err(imap_err)?
        .try_collect()
        .await
        .map_err(imap_err)?;
    Ok(uids.iter().all(|uid| {
        fetched
            .iter()
            .any(|f| f.uid == Some(*uid) && f.flags().any(|x| has(&x)) == on)
    }))
}

/// Markierung lokal setzen. „Ungelesen“ verwirft eine vorgemerkte
/// Gelesen-Markierung, damit sie nicht nachträglich an den Server geht.
pub fn set_local_flag(
    conn: &mut Connection,
    account: &str,
    folder_id: i64,
    uidvalidity: u32,
    uids: &[u32],
    flag: Flag,
    on: bool,
) -> Result<usize> {
    let tx = conn.transaction()?;
    let current: Option<Option<u32>> = tx
        .query_row(
            "SELECT uidvalidity FROM folders WHERE id = ?1 AND account_id = ?2",
            params![folder_id, account],
            |r| r.get(0),
        )
        .optional()?;
    if current.flatten() != Some(uidvalidity) {
        return Err(Error::UidValidityChanged);
    }
    let mut n = 0;
    for uid in uids {
        let flags: Option<String> = tx
            .query_row(
                "SELECT flags FROM messages WHERE account_id = ?1 AND folder_id = ?2 AND uid = ?3",
                params![account, folder_id, uid],
                |r| r.get(0),
            )
            .optional()?;
        let Some(flags) = flags else { continue };
        let mut list: Vec<&str> = flags
            .split_whitespace()
            .filter(|f| *f != flag.imap())
            .collect();
        if on {
            list.push(flag.imap());
        }
        let pending_clear = flag == Flag::Seen && !on;
        tx.execute(
            "UPDATE messages SET flags = ?4,
                 seen_pending = CASE WHEN ?5 THEN 0 ELSE seen_pending END
             WHERE account_id = ?1 AND folder_id = ?2 AND uid = ?3",
            params![account, folder_id, uid, list.join(" "), pending_clear],
        )?;
        n += 1;
    }
    tx.commit()?;
    Ok(n)
}
