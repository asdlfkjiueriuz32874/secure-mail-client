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
//! - Im Hintergrund (#147, `enqueue`/`push_pending`): Die lokale Kopie wird
//!   sofort entfernt, der Auftrag im Tresor vorgemerkt und beim nächsten
//!   Abgleich zuerst gesendet. Vorgemerkte UIDs lädt der Abgleich nicht
//!   erneut. Lehnt der Server ab oder ändert sich die UIDVALIDITY, verfällt
//!   die Vormerkung und die Nachricht kommt beim Abgleich zurück (nichts geht
//!   verloren); bei Netzfehlern bleibt sie vorgemerkt.
//! - Direkt (`execute`): Die lokale Kopie wird erst nach Erfolg auf dem
//!   Server entfernt.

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
pub(crate) async fn mark_and_expunge(session: &mut ImapSession, set: &str) -> Result<()> {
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

/// Löschen im Hintergrund (#147): Auftrag vormerken und die lokale Kopie
/// sofort entfernen (eine Transaktion). Der Server folgt beim Abgleich.
pub fn enqueue(conn: &mut Connection, account: &str, plan: &Plan) -> Result<Outcome> {
    let tx = conn.transaction()?;
    let known: Option<Option<u32>> = tx
        .query_row(
            "SELECT uidvalidity FROM folders WHERE id = ?1 AND account_id = ?2",
            params![plan.folder_id, account],
            |r| r.get(0),
        )
        .optional()?;
    match known {
        Some(Some(v)) if v == plan.uidvalidity => {}
        Some(_) => return Err(Error::UidValidityChanged),
        None => return Err(Error::NotFound),
    }
    let mut n = 0;
    for uid in &plan.uids {
        tx.execute(
            "INSERT INTO pending_removals (account_id, folder_id, uidvalidity, uid, to_trash)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (folder_id, uid) DO UPDATE SET
                 uidvalidity = excluded.uidvalidity, to_trash = excluded.to_trash",
            params![
                account,
                plan.folder_id,
                plan.uidvalidity,
                uid,
                plan.trash.is_some()
            ],
        )?;
        n += tx.execute(
            "DELETE FROM messages WHERE folder_id = ?1 AND account_id = ?2 AND uid = ?3",
            params![plan.folder_id, account, uid],
        )?;
    }
    tx.commit()?;
    Ok(match plan.trash {
        Some(_) => Outcome::MovedToTrash(n),
        None => Outcome::Deleted(n),
    })
}

/// Vorgemerkte UIDs eines Ordners (lädt der Abgleich nicht erneut).
pub fn pending_uids(conn: &Connection, account: &str, folder: i64) -> Result<Vec<u32>> {
    let mut st =
        conn.prepare("SELECT uid FROM pending_removals WHERE account_id = ?1 AND folder_id = ?2")?;
    let v = st
        .query_map(params![account, folder], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<u32>>>()?;
    Ok(v)
}

/// Zahl der vorgemerkten Löschaufträge eines Kontos.
pub fn pending_count(conn: &Connection, account: &str) -> Result<usize> {
    let n: i64 = conn.query_row(
        "SELECT count(*) FROM pending_removals WHERE account_id = ?1",
        [account],
        |r| r.get(0),
    )?;
    Ok(n as usize)
}

fn drop_pending(conn: &Connection, account: &str, folder: i64, uids: &[u32]) -> Result<()> {
    for uid in uids {
        conn.execute(
            "DELETE FROM pending_removals WHERE account_id = ?1 AND folder_id = ?2 AND uid = ?3",
            params![account, folder, uid],
        )?;
    }
    Ok(())
}

/// Sendet vorgemerkte Löschaufträge (vor dem Abgleich). Gibt die Zahl der
/// erledigten Nachrichten zurück. Netzfehler: Vormerkung bleibt, Fehler.
/// Vom Server abgelehnt oder geänderte UIDVALIDITY: Vormerkung verfällt
/// (die Nachricht kommt beim Abgleich zurück); der erste solche Fehler wird
/// nach dem Durchlauf gemeldet.
pub async fn push_pending<D: Db>(
    session: &mut ImapSession,
    account: &str,
    db: &D,
) -> Result<usize> {
    type Row = (i64, String, Option<u32>, u32, u32, bool);
    let rows: Vec<Row> = db.run(|c| {
        let mut st = c.prepare(
            "SELECT p.folder_id, f.name, f.uidvalidity, p.uidvalidity, p.uid, p.to_trash
             FROM pending_removals p JOIN folders f ON f.id = p.folder_id
             WHERE p.account_id = ?1 ORDER BY p.folder_id, p.uid",
        )?;
        let v = st
            .query_map([account], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<Row>>>()?;
        Ok(v)
    })?;
    // Aufträge je (Ordner, Name, aktuelle und vorgemerkte UIDVALIDITY,
    // Papierkorb ja/nein).
    type Key = (i64, String, Option<u32>, u32, bool);
    let mut groups: Vec<(Key, Vec<u32>)> = Vec::new();
    for (folder, name, current, validity, uid, to_trash) in rows {
        let key = (folder, name, current, validity, to_trash);
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, v)) => v.push(uid),
            None => groups.push((key, vec![uid])),
        }
    }
    let mut done = 0;
    let mut refused: Option<Error> = None;
    for ((folder, name, current, validity, to_trash), uids) in groups {
        // UIDs gehören zu einem alten Stand: nichts auf dem Server ändern.
        if current != Some(validity) {
            db.run(|c| drop_pending(c, account, folder, &uids))?;
            refused.get_or_insert(Error::UidValidityChanged);
            continue;
        }
        let trash = if to_trash {
            match db.run(|c| trash_folder(c, account))? {
                Some(t) => Some(t),
                None => {
                    db.run(|c| drop_pending(c, account, folder, &uids))?;
                    refused.get_or_insert(Error::InvalidInput(
                        "Kein Papierkorb mehr vorhanden; Nachrichten wurden nicht gelöscht",
                    ));
                    continue;
                }
            }
        } else {
            None
        };
        for chunk in uids.chunks(MAX_PER_REQUEST) {
            let plan = Plan {
                folder_id: folder,
                folder: name.clone(),
                uidvalidity: validity,
                uids: chunk.to_vec(),
                trash: trash.clone(),
            };
            match execute(db, session, account, &plan).await {
                Ok(_) => {
                    db.run(|c| drop_pending(c, account, folder, chunk))?;
                    done += chunk.len();
                }
                Err(
                    e @ (Error::DeleteUnsupported | Error::UidValidityChanged | Error::Protocol),
                ) => {
                    // Vom Server abgelehnt: verfällt, kommt beim Abgleich zurück.
                    db.run(|c| drop_pending(c, account, folder, chunk))?;
                    refused.get_or_insert(e);
                }
                Err(e) => return Err(e),
            }
        }
    }
    match refused {
        Some(e) => Err(e),
        None => Ok(done),
    }
}
