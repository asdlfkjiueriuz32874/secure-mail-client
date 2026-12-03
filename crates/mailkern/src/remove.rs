//! Nachrichten löschen.
//!
//! - Normalfall: Verschieben in den Papierkorb des Servers (`UID MOVE`,
//!   RFC 6851; sonst `UID COPY` + `\Deleted` + `UID EXPUNGE`, RFC 4315).
//! - Im Papierkorb oder ohne Papierkorb: endgültig löschen, nur nach
//!   ausdrücklicher Bestätigung (`permanent`).
//! - Ein einfaches `EXPUNGE` wird nie gesendet: Es würde auch Nachrichten
//!   entfernen, die ein anderes Programm als gelöscht markiert hat. Fehlen
//!   MOVE und UIDPLUS, wird nicht gelöscht.
//! - Vor dem Verändern wird UIDVALIDITY geprüft; bei Abweichung gehören die
//!   lokalen UIDs zu einem alten Stand und es wird nichts gelöscht.
//! - Die lokale Kopie wird erst nach Erfolg auf dem Server entfernt.

use futures::TryStreamExt;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

use crate::error::{Error, Result};
use crate::imap::ImapSession;
use crate::store::{self, Db};
use crate::sync::imap_err;

/// Höchstzahl an Nachrichten je Löschauftrag.
pub const MAX_PER_REQUEST: usize = 1000;

/// Vom Kern aus dem Tresor ermittelter Auftrag.
#[derive(Clone, Debug)]
pub struct Plan {
    pub folder_id: i64,
    pub folder: String,
    pub uidvalidity: u32,
    pub uids: Vec<u32>,
    /// Ziel beim Verschieben; `None` = endgültig löschen.
    pub trash: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind", content = "count")]
pub enum Outcome {
    MovedToTrash(usize),
    Deleted(usize),
}

/// Muss im Ordner endgültig gelöscht werden (Papierkorb oder keiner vorhanden)?
pub fn is_permanent(conn: &Connection, account: &str, folder_id: i64) -> Result<bool> {
    let su: Option<Option<String>> = conn
        .query_row(
            "SELECT special_use FROM folders WHERE id = ?1 AND account_id = ?2",
            params![folder_id, account],
            |r| r.get(0),
        )
        .optional()?;
    let su = su.ok_or(Error::NotFound)?;
    Ok(su.as_deref() == Some("trash") || trash_folder(conn, account)?.is_none())
}

fn trash_folder(conn: &Connection, account: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT name FROM folders WHERE account_id = ?1 AND special_use = 'trash'
             AND selectable = 1 ORDER BY id LIMIT 1",
            [account],
            |r| r.get(0),
        )
        .optional()?)
}

/// Ermittelt den Auftrag. Alle Nachrichten müssen zum Konto und Ordner
/// gehören. Endgültiges Löschen verlangt `permanent_confirmed`.
pub fn plan(
    conn: &Connection,
    account: &str,
    folder_id: i64,
    message_ids: &[i64],
    permanent_confirmed: bool,
) -> Result<Plan> {
    if message_ids.is_empty() || message_ids.len() > MAX_PER_REQUEST {
        return Err(Error::InvalidInput("Ungültige Anzahl an Nachrichten"));
    }
    let (folder, uidvalidity, special): (String, Option<u32>, Option<String>) = conn
        .query_row(
            "SELECT name, uidvalidity, special_use FROM folders
             WHERE id = ?1 AND account_id = ?2 AND selectable = 1",
            params![folder_id, account],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?
        .ok_or(Error::NotFound)?;
    let uidvalidity = uidvalidity.ok_or(Error::NotFound)?;
    let mut uids = Vec::with_capacity(message_ids.len());
    for id in message_ids {
        let uid: u32 = conn
            .query_row(
                "SELECT uid FROM messages WHERE id = ?1 AND account_id = ?2 AND folder_id = ?3",
                params![id, account, folder_id],
                |r| r.get(0),
            )
            .optional()?
            .ok_or(Error::NotFound)?;
        uids.push(uid);
    }
    uids.sort_unstable();
    uids.dedup();
    let trash = match special.as_deref() {
        Some("trash") => None,
        _ => trash_folder(conn, account)?,
    };
    if trash.is_none() && !permanent_confirmed {
        return Err(Error::ConfirmPermanentDelete);
    }
    Ok(Plan {
        folder_id,
        folder,
        uidvalidity,
        uids,
        trash,
    })
}

fn uid_set(uids: &[u32]) -> String {
    uids.iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(",")
}

/// Führt den Auftrag auf dem Server aus und entfernt danach die lokalen Kopien.
pub async fn execute<D: Db>(
    db: &D,
    session: &mut ImapSession,
    account: &str,
    plan: &Plan,
) -> Result<Outcome> {
    // Gesperrt oder alte Sitzung: nichts auf dem Server verändern.
    db.run(|c| store::local_uids(c, account, plan.folder_id).map(|_| ()))?;
    let caps = session.capabilities().await.map_err(imap_err)?;
    let can_move = caps.has_str("MOVE");
    let uidplus = caps.has_str("UIDPLUS");
    if !uidplus && !(can_move && plan.trash.is_some()) {
        return Err(Error::DeleteUnsupported);
    }

    let mbox = session.select(&plan.folder).await.map_err(imap_err)?;
    if mbox.uid_validity != Some(plan.uidvalidity) {
        return Err(Error::UidValidityChanged);
    }
    let set = uid_set(&plan.uids);
    match &plan.trash {
        Some(trash) if can_move => {
            session.uid_mv(&set, trash).await.map_err(imap_err)?;
        }
        Some(trash) => {
            session.uid_copy(&set, trash).await.map_err(imap_err)?;
            mark_and_expunge(session, &set).await?;
        }
        None => mark_and_expunge(session, &set).await?,
    }
    let n =
        db.run(|c| store::delete_uids(c, account, plan.folder_id, plan.uidvalidity, &plan.uids))?;
    Ok(match plan.trash {
        Some(_) => Outcome::MovedToTrash(n),
        None => Outcome::Deleted(n),
    })
}

/// `\Deleted` setzen und nur genau diese UIDs entfernen (UIDPLUS).
async fn mark_and_expunge(session: &mut ImapSession, set: &str) -> Result<()> {
    let _: Vec<_> = session
        .uid_store(set, "+FLAGS.SILENT (\\Deleted)")
        .await
        .map_err(imap_err)?
        .try_collect()
        .await
        .map_err(imap_err)?;
    let _: Vec<_> = session
        .uid_expunge(set)
        .await
        .map_err(imap_err)?
        .try_collect()
        .await
        .map_err(imap_err)?;
    Ok(())
}
