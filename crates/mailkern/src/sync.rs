//! IMAP-Abgleich: Ordner und Nachrichten vom Server in den Tresor.
//!
//! - Ordner werden nur gelesen (`EXAMINE`); der Abgleich verändert nichts
//!   auf dem Server.
//! - Jede Änderung an der Datenbank läuft über [`Db`], die an die
//!   Tresor-Sitzung gebunden ist: Nach einer Sperre wird nichts mehr
//!   geschrieben.
//! - Hat sich UIDVALIDITY geändert, werden die lokalen Nachrichten des Ordners
//!   verworfen; Ergebnisse, die zum alten Stand gehören, weist die Datenbank
//!   zurück (`UidValidityChanged`).
//! - Grenzen: Nachrichten über [`mime::MAX_MESSAGE`] werden nur mit
//!   Kopfzeilen gespeichert; je Lauf höchstens [`MAX_NEW_PER_FOLDER`] neue
//!   Nachrichten je Ordner.

use std::collections::HashSet;

use async_imap::imap_proto::NameAttribute;
use async_imap::types::{Fetch, Flag};
use futures::TryStreamExt;

use crate::error::{Error, Result};
use crate::imap::ImapSession;
use crate::mime;
use crate::store::{self, Db, NewMessage, RemoteFolder, SpecialUse};

pub const MAX_NEW_PER_FOLDER: usize = 2000;
pub const MAX_FOLDERS: usize = 500;
const BATCH: usize = 25;

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub folders: usize,
    pub new_messages: usize,
    pub removed: usize,
    /// Ordner, deren UIDVALIDITY sich geändert hat (lokal neu geladen).
    pub reset_folders: usize,
    /// Gesendete Gelesen-Markierungen.
    pub flags_sent: usize,
    /// Per CONDSTORE (`CHANGEDSINCE`) geholte geänderte Markierungen.
    pub flag_changes: usize,
}

pub(crate) fn imap_err(e: async_imap::error::Error) -> Error {
    use async_imap::error::Error as E;
    match e {
        E::Io(_) | E::ConnectionLost => Error::Connect,
        _ => Error::Protocol,
    }
}

fn special_use(name: &str, attrs: &[NameAttribute<'_>]) -> Option<SpecialUse> {
    if name.eq_ignore_ascii_case("INBOX") {
        return Some(SpecialUse::Inbox);
    }
    for a in attrs {
        match a {
            NameAttribute::Sent => return Some(SpecialUse::Sent),
            NameAttribute::Drafts => return Some(SpecialUse::Drafts),
            NameAttribute::Trash => return Some(SpecialUse::Trash),
            NameAttribute::Junk => return Some(SpecialUse::Junk),
            NameAttribute::Archive => return Some(SpecialUse::Archive),
            _ => {}
        }
    }
    None
}

fn flags_string<'a>(flags: impl Iterator<Item = Flag<'a>>) -> String {
    let mut v: Vec<String> = flags
        .filter_map(|f| match f {
            Flag::Seen => Some("\\Seen".into()),
            Flag::Answered => Some("\\Answered".into()),
            Flag::Flagged => Some("\\Flagged".into()),
            Flag::Deleted => Some("\\Deleted".into()),
            Flag::Draft => Some("\\Draft".into()),
            // Schlüsselwörter (Labels); nur gültige Atome, begrenzte Zahl.
            Flag::Custom(k) if crate::labels::valid_keyword(&k) => Some(k.into_owned()),
            _ => None,
        })
        .take(5 + crate::labels::MAX_KEYWORDS)
        .collect();
    v.sort();
    v.join(" ")
}

fn uid_set(uids: &[u32]) -> String {
    uids.iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(",")
}

/// Gleicht ein Konto vollständig ab.
pub async fn sync_account<D: Db>(
    session: &mut ImapSession,
    account: &str,
    db: &D,
) -> Result<Report> {
    let mut report = Report::default();

    // 1. Ordner
    let names: Vec<_> = session
        .list(Some(""), Some("*"))
        .await
        .map_err(imap_err)?
        .try_collect()
        .await
        .map_err(imap_err)?;
    if names.len() > MAX_FOLDERS {
        return Err(Error::Protocol);
    }
    let remote: Vec<RemoteFolder> = names
        .iter()
        .filter(|n| !n.name().contains(['\r', '\n', '\0']))
        .map(|n| RemoteFolder {
            name: n.name().to_owned(),
            delimiter: n.delimiter().map(str::to_owned),
            special_use: special_use(n.name(), n.attributes()),
            selectable: !n
                .attributes()
                .iter()
                .any(|a| matches!(a, NameAttribute::NoSelect)),
        })
        .collect();
    db.run(|c| store::sync_folders(c, account, &remote))?;
    let folders = db.run(|c| store::local_folders(c, account))?;
    report.folders = folders.len();

    // 2. Eigene Gelesen-Markierungen zuerst an den Server.
    report.flags_sent = push_seen(session, account, db).await?;
    // Vorgemerkte Löschaufträge zuerst (#147).
    crate::remove::push_pending(session, account, db).await?;

    // CONDSTORE (RFC 7162): Server meldet je Ordner HIGHESTMODSEQ; dann
    // werden nur geänderte Markierungen geholt. Ohne Unterstützung wie bisher.
    let condstore = session
        .capabilities()
        .await
        .map(|c| c.has_str("CONDSTORE"))
        .unwrap_or(false)
        && session
            .run_command_and_check_ok("ENABLE CONDSTORE")
            .await
            .is_ok();

    // 3. Nachrichten je Ordner
    for f in folders.iter().filter(|f| f.selectable) {
        sync_folder(session, account, f.id, &f.name, db, condstore, &mut report).await?;
    }
    Ok(report)
}

/// Gleicht nur einen Ordner ab (Kontextmenü „Ordner abgleichen“,
/// Feature 39). Vorgemerkte Gelesen-Markierungen gehen vorher an den
/// Server; die Ordnerliste bleibt unverändert.
pub async fn sync_single_folder<D: Db>(
    session: &mut ImapSession,
    account: &str,
    folder: i64,
    db: &D,
) -> Result<Report> {
    let f = db
        .run(|c| store::local_folders(c, account))?
        .into_iter()
        .find(|f| f.id == folder)
        .ok_or(Error::NotFound)?;
    if !f.selectable {
        return Err(Error::InvalidInput(
            "Dieser Ordner enthält keine Nachrichten",
        ));
    }
    let mut report = Report {
        folders: 1,
        ..Report::default()
    };
    report.flags_sent = push_seen(session, account, db).await?;
    // Vorgemerkte Löschaufträge zuerst (#147).
    crate::remove::push_pending(session, account, db).await?;
    let condstore = session
        .capabilities()
        .await
        .map(|c| c.has_str("CONDSTORE"))
        .unwrap_or(false)
        && session
            .run_command_and_check_ok("ENABLE CONDSTORE")
            .await
            .is_ok();
    sync_folder(session, account, f.id, &f.name, db, condstore, &mut report).await?;
    Ok(report)
}

/// Sendet lokal vorgemerkte Gelesen-Markierungen (`UID STORE +FLAGS.SILENT
/// (\Seen)`). Ändert sich die UIDVALIDITY, verfallen die Vormerkungen.
/// Gibt die Zahl gesendeter Markierungen zurück.
pub async fn push_seen<D: Db>(session: &mut ImapSession, account: &str, db: &D) -> Result<usize> {
    let mut sent = 0;
    for (folder, name) in db.run(|c| store::folders_with_pending_seen(c, account))? {
        let (known, uids) = db.run(|c| store::pending_seen(c, account, folder))?;
        if uids.is_empty() {
            continue;
        }
        let mbox = session.select(&name).await.map_err(imap_err)?;
        if mbox.uid_validity.is_none() || mbox.uid_validity != known {
            db.run(|c| store::drop_seen_pending(c, account, folder))?;
            continue;
        }
        for chunk in uids.chunks(500) {
            let _: Vec<Fetch> = session
                .uid_store(uid_set(chunk), "+FLAGS.SILENT (\\Seen)")
                .await
                .map_err(imap_err)?
                .try_collect()
                .await
                .map_err(imap_err)?;
            db.run(|c| store::clear_seen_pending(c, account, folder, chunk))?;
            sent += chunk.len();
        }
    }
    sent += push_marks(session, account, db).await?;
    Ok(sent)
}

/// Sendet vorgemerkte Markierungen „Beantwortet“/„Weitergeleitet“ (#152,
/// `UID STORE +FLAGS.SILENT`). Lehnt der Server eine Markierung ab (z. B.
/// keine eigenen Schlüsselwörter erlaubt), bleibt sie nur lokal und die
/// Vormerkung verfällt; der Abgleich läuft weiter.
async fn push_marks<D: Db>(session: &mut ImapSession, account: &str, db: &D) -> Result<usize> {
    use async_imap::error::Error as E;
    let mut sent = 0;
    for (folder, name) in db.run(|c| store::folders_with_pending_flags(c, account))? {
        let (known, items) = db.run(|c| store::pending_flags(c, account, folder))?;
        if items.is_empty() {
            continue;
        }
        let mbox = session.select(&name).await.map_err(imap_err)?;
        if mbox.uid_validity.is_none() || mbox.uid_validity != known {
            db.run(|c| store::drop_flags_pending(c, account, folder))?;
            continue;
        }
        // Je Kombination von Markierungen ein Befehl.
        let mut groups: std::collections::BTreeMap<String, Vec<u32>> = Default::default();
        for (uid, f) in items {
            // Nur bekannte Markierungen (Spalte wird nur vom Kern gesetzt).
            let f: Vec<&str> = f
                .split_whitespace()
                .filter(|x| *x == "\\Answered" || *x == "$Forwarded")
                .collect();
            groups.entry(f.join(" ")).or_default().push(uid);
        }
        for (flags, uids) in groups {
            for chunk in uids.chunks(500) {
                if !flags.is_empty() {
                    let r: std::result::Result<Vec<Fetch>, E> = match session
                        .uid_store(uid_set(chunk), format!("+FLAGS.SILENT ({flags})"))
                        .await
                    {
                        Ok(st) => st.try_collect().await,
                        Err(e) => Err(e),
                    };
                    match r {
                        Ok(_) => sent += chunk.len(),
                        Err(E::No(_) | E::Bad(_)) => {}
                        Err(e) => return Err(imap_err(e)),
                    }
                }
                db.run(|c| store::clear_flags_pending(c, account, folder, chunk))?;
            }
        }
    }
    Ok(sent)
}

/// Lädt die angegebenen Nachrichten (Größe zuerst; zu große nur mit Kopf).
/// Der Ordner muss ausgewählt sein. Gibt die Zahl neu abgelegter zurück.
async fn download<D: Db>(
    session: &mut ImapSession,
    account: &str,
    folder: i64,
    uidvalidity: u32,
    uids: &[u32],
    db: &D,
) -> Result<usize> {
    let mut added = 0;
    for chunk in uids.chunks(BATCH) {
        // Erst Größen, dann nur passende Nachrichten vollständig laden.
        let sizes: Vec<Fetch> = session
            .uid_fetch(uid_set(chunk), "(UID RFC822.SIZE)")
            .await
            .map_err(imap_err)?
            .try_collect()
            .await
            .map_err(imap_err)?;
        let mut small = Vec::new();
        let mut large = Vec::new();
        for f in &sizes {
            let Some(uid) = f.uid else { continue };
            if (f.size.unwrap_or(u32::MAX) as usize) <= mime::MAX_MESSAGE {
                small.push(uid);
            } else {
                large.push(uid);
            }
        }

        let mut msgs = Vec::new();
        if !small.is_empty() {
            let full: Vec<Fetch> = session
                .uid_fetch(
                    uid_set(&small),
                    "(UID FLAGS RFC822.SIZE INTERNALDATE BODY.PEEK[])",
                )
                .await
                .map_err(imap_err)?
                .try_collect()
                .await
                .map_err(imap_err)?;
            for f in &full {
                let Some(uid) = f.uid else { continue };
                if !small.contains(&uid) {
                    continue; // nicht angefordert
                }
                let raw = f.body().map(<[u8]>::to_vec);
                if raw.as_ref().is_some_and(|r| r.len() > mime::MAX_MESSAGE) {
                    continue;
                }
                msgs.push(NewMessage {
                    uid,
                    flags: flags_string(f.flags()),
                    size: f.size.unwrap_or(0),
                    internal_date: f.internal_date().map(|d| d.timestamp()),
                    raw,
                    header: None,
                });
            }
        }
        if !large.is_empty() {
            let heads: Vec<Fetch> = session
                .uid_fetch(
                    uid_set(&large),
                    "(UID FLAGS RFC822.SIZE INTERNALDATE BODY.PEEK[HEADER])",
                )
                .await
                .map_err(imap_err)?
                .try_collect()
                .await
                .map_err(imap_err)?;
            for f in &heads {
                let Some(uid) = f.uid else { continue };
                if !large.contains(&uid) {
                    continue;
                }
                msgs.push(NewMessage {
                    uid,
                    flags: flags_string(f.flags()),
                    size: f.size.unwrap_or(0),
                    internal_date: f.internal_date().map(|d| d.timestamp()),
                    raw: None,
                    header: f.header().map(|h| h[..h.len().min(256 * 1024)].to_vec()),
                });
            }
        }
        added += db.run(|c| store::insert_messages(c, account, folder, uidvalidity, msgs))?;
    }

    Ok(added)
}

/// Höchstzahl Treffer der Server-Suche, die nachgeladen werden.
pub const MAX_SERVER_HITS: usize = 200;

/// Server-Suche in einem Ordner (IMAP `UID SEARCH`, nur lesend über
/// EXAMINE). Treffer, die lokal fehlen, werden wie beim Abgleich geladen.
/// Gibt die UIDs der Treffer zurück (neueste zuerst, höchstens
/// [`MAX_SERVER_HITS`]). Geänderte UIDVALIDITY: Abbruch, nichts übernommen.
pub async fn server_search<D: Db>(
    session: &mut ImapSession,
    account: &str,
    folder: i64,
    name: &str,
    criteria: &str,
    db: &D,
) -> Result<Vec<u32>> {
    let mbox = session.examine(name).await.map_err(imap_err)?;
    let uidvalidity = mbox.uid_validity.ok_or(Error::Protocol)?;
    let known = db.run(|c| store::folder_uidvalidity(c, account, folder))?;
    if known != Some(uidvalidity) {
        return Err(Error::UidValidityChanged);
    }
    let mut found: Vec<u32> = session
        .uid_search(criteria)
        .await
        .map_err(imap_err)?
        .into_iter()
        .collect();
    found.sort_unstable_by(|a, b| b.cmp(a));
    found.truncate(MAX_SERVER_HITS);
    let local: HashSet<u32> = db
        .run(|c| store::local_uids(c, account, folder))?
        .into_iter()
        .collect();
    let missing: Vec<u32> = found
        .iter()
        .copied()
        .filter(|u| !local.contains(u))
        .collect();
    if !missing.is_empty() {
        download(session, account, folder, uidvalidity, &missing, db).await?;
    }
    Ok(found)
}

async fn sync_folder<D: Db>(
    session: &mut ImapSession,
    account: &str,
    folder: i64,
    name: &str,
    db: &D,
    condstore: bool,
    report: &mut Report,
) -> Result<()> {
    let mbox = session.examine(name).await.map_err(imap_err)?;
    let uidvalidity = mbox.uid_validity.ok_or(Error::Protocol)?;
    if db.run(|c| store::set_uidvalidity(c, account, folder, uidvalidity))? {
        report.reset_folders += 1;
    }
    let server_modseq = if condstore { mbox.highest_modseq } else { None };
    let known_modseq = if server_modseq.is_some() {
        db.run(|c| store::folder_modseq(c, account, folder))?
    } else {
        None
    };

    let server: HashSet<u32> = if mbox.exists == 0 {
        HashSet::new()
    } else {
        session.uid_search("ALL").await.map_err(imap_err)?
    };
    let local: HashSet<u32> = db
        .run(|c| store::local_uids(c, account, folder))?
        .into_iter()
        .collect();

    // Auf dem Server gelöschte Nachrichten entfernen.
    let gone: Vec<u32> = local.difference(&server).copied().collect();
    if !gone.is_empty() {
        report.removed += db.run(|c| store::delete_uids(c, account, folder, uidvalidity, &gone))?;
    }

    // Markierungen bekannter Nachrichten aktualisieren. Mit CONDSTORE nur
    // geänderte (`CHANGEDSINCE`), bei gleichem HIGHESTMODSEQ gar keine.
    let known: Vec<u32> = local.intersection(&server).copied().collect();
    let changed_since = match (known_modseq, server_modseq) {
        (Some(old), Some(new)) if new <= old => Some(None),
        (Some(old), Some(_)) => Some(Some(old)),
        _ => None,
    };
    if let Some(Some(old)) = changed_since
        && !known.is_empty()
    {
        let fetches: Vec<Fetch> = session
            .uid_fetch("1:*", format!("(UID FLAGS) (CHANGEDSINCE {old})"))
            .await
            .map_err(imap_err)?
            .try_collect()
            .await
            .map_err(imap_err)?;
        let flags: Vec<(u32, String)> = fetches
            .iter()
            .filter_map(|f| Some((f.uid?, flags_string(f.flags()))))
            .filter(|(u, _)| local.contains(u))
            .collect();
        report.flag_changes += flags.len();
        db.run(|c| store::update_flags(c, account, folder, uidvalidity, &flags))?;
    }
    for chunk in known.chunks(500).filter(|_| changed_since.is_none()) {
        let fetches: Vec<Fetch> = session
            .uid_fetch(uid_set(chunk), "(UID FLAGS)")
            .await
            .map_err(imap_err)?
            .try_collect()
            .await
            .map_err(imap_err)?;
        let flags: Vec<(u32, String)> = fetches
            .iter()
            .filter_map(|f| Some((f.uid?, flags_string(f.flags()))))
            .collect();
        db.run(|c| store::update_flags(c, account, folder, uidvalidity, &flags))?;
    }

    // Neue Nachrichten, neueste zuerst. Mit Umfang „letzte n Monate“ nur
    // Nachrichten ab dem Stichtag (Feature 35); ältere bleiben auf dem Server.
    let since = db.run(|c| crate::account::sync_since(c, account))?;
    let wanted: HashSet<u32> = match since {
        Some(ts) if !server.is_empty() => session
            .uid_search(format!("SINCE {}", imap_date(ts)))
            .await
            .map_err(imap_err)?
            .into_iter()
            .filter(|u| server.contains(u))
            .collect(),
        _ => server.clone(),
    };
    // Vorgemerkte Löschaufträge (#147) nicht erneut laden.
    let pending: HashSet<u32> = db
        .run(|c| crate::remove::pending_uids(c, account, folder))?
        .into_iter()
        .collect();
    let mut new: Vec<u32> = wanted
        .difference(&local)
        .filter(|u| !pending.contains(u))
        .copied()
        .collect();
    new.sort_unstable_by(|a, b| b.cmp(a));
    new.truncate(MAX_NEW_PER_FOLDER);

    report.new_messages += download(session, account, folder, uidvalidity, &new, db).await?;

    db.run(|c| store::set_uidnext(c, account, folder, mbox.uid_next))?;
    // Erst nach vollständigem Abgleich merken (Abbruch: nächstes Mal neu).
    db.run(|c| store::set_folder_modseq(c, account, folder, server_modseq))?;
    Ok(())
}

/// Datum für IMAP `SEARCH SINCE` (RFC 3501: `d-Mon-yyyy`, UTC).
fn imap_date(ts: i64) -> String {
    let t = jiff::Timestamp::from_second(ts).unwrap_or(jiff::Timestamp::UNIX_EPOCH);
    crate::search::imap_date(jiff::tz::TimeZone::UTC.to_datetime(t).date())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imap_datum() {
        assert_eq!(imap_date(1_796_342_400), "4-Dec-2026");
        assert_eq!(imap_date(0), "1-Jan-1970");
    }

    #[test]
    fn uid_menge() {
        assert_eq!(uid_set(&[3, 1, 2]), "3,1,2");
    }

    #[test]
    fn markierungen_sortiert() {
        let f = vec![Flag::Seen, Flag::Answered, Flag::Recent];
        assert_eq!(flags_string(f.into_iter()), "\\Answered \\Seen");
    }
}
