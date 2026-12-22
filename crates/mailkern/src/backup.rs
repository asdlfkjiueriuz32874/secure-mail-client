//! Sicherung und Wiederherstellung (Konzept Abschn. 7).
//!
//! Gesichert wird, was es nur auf diesem Gerät gibt: private (und
//! öffentliche) OpenPGP-Schlüssel, lokale Entwürfe mit Anhängen,
//! Konfliktfassungen und ausstehende Kalender-/Kontaktänderungen, Einträge
//! nur auf diesem Gerät sowie der Postausgang. Dazu die Kontoeinstellungen
//! ohne Passwörter (die liegen nur im Schlüsselbund des Systems), damit die
//! Daten nach einem Zurücksetzen wieder einem Konto zugeordnet werden können.
//! Nachrichten selbst liegen auf dem Server und werden neu abgeglichen.
//!
//! Die Datei wird mit einem eigenen Wiederherstellungsgeheimnis verschlüsselt
//! ([`tresor::backup`]). Beim Wiederherstellen bleiben Sendeaufträge
//! angehalten (Status „unklar“): gesendet wird erst nach Prüfung und
//! ausdrücklicher Bestätigung.
//!
//! Aufbau des Klartexts: `u32` Länge des Verzeichnisses (JSON) | Verzeichnis |
//! Binärdaten, auf die das Verzeichnis mit Versatz und Länge zeigt.

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::error::{Error, Result};

const FORMAT: u32 = 1;
const SECRET_KEY: &str = "backup_secret";
const LAST_KEY: &str = "backup_last";
/// Dateiendung einer Sicherung.
pub const EXTENSION: &str = "smcsicherung";
/// Hinweis an wiederhergestellten Sendeaufträgen.
pub const RESTORED_NOTE: &str = "Aus einer Sicherung wiederhergestellt. Bitte prüfen, ob die Nachricht bereits gesendet wurde, und erst dann erneut senden.";

/// Was eine Sicherung enthält oder was wiederhergestellt wurde.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Contents {
    pub accounts: usize,
    pub keys: usize,
    pub drafts: usize,
    pub attachments: usize,
    pub outbox: usize,
    pub dav_items: usize,
    /// Bereits vorhandene Einträge, die unverändert blieben.
    pub skipped: usize,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
struct Blob {
    off: u64,
    len: u64,
}

#[derive(Serialize, Deserialize)]
struct AccountRec {
    id: String,
    name: String,
    email: String,
    username: String,
    imap_host: String,
    imap_port: i64,
    imap_security: String,
    smtp_host: String,
    smtp_port: i64,
    smtp_security: String,
    signature: String,
    sync_minutes: i64,
}

#[derive(Serialize, Deserialize)]
struct KeyRec {
    account_id: Option<String>,
    secret: bool,
    data: Blob,
}

#[derive(Serialize, Deserialize)]
struct AttachmentRec {
    name: String,
    mime: String,
    data: Blob,
}

#[derive(Serialize, Deserialize)]
struct DraftRec {
    account_id: String,
    to: String,
    cc: String,
    bcc: String,
    subject: String,
    body: String,
    html: Option<String>,
    encrypt: bool,
    sign: bool,
    protected: bool,
    in_reply_to: Option<String>,
    refs: String,
    created: i64,
    updated: i64,
    attachments: Vec<AttachmentRec>,
}

#[derive(Serialize, Deserialize)]
struct OutboxRec {
    account_id: String,
    raw: Blob,
    env_from: String,
    env_to: String,
    subject: String,
    created: i64,
}

#[derive(Serialize, Deserialize)]
struct DavAccountRec {
    id: String,
    name: String,
    url: String,
    username: String,
    local: bool,
    active: bool,
    sync_minutes: i64,
}

#[derive(Serialize, Deserialize)]
struct DavCollectionRec {
    account_id: String,
    kind: String,
    href: String,
    name: String,
    color: Option<String>,
    enabled: bool,
    items: Vec<DavItemRec>,
}

#[derive(Serialize, Deserialize)]
struct DavItemRec {
    href: String,
    etag: Option<String>,
    raw: String,
    title: String,
    subtitle: String,
    start_at: Option<i64>,
    end_at: Option<i64>,
    recurring: bool,
    conflict_raw: Option<String>,
    pending: Option<String>,
    base_raw: Option<String>,
    pending_error: Option<String>,
    server_gone: bool,
}

#[derive(Serialize, Deserialize)]
struct Manifest {
    format: u32,
    created: i64,
    accounts: Vec<AccountRec>,
    keys: Vec<KeyRec>,
    drafts: Vec<DraftRec>,
    outbox: Vec<OutboxRec>,
    dav_accounts: Vec<DavAccountRec>,
    collections: Vec<DavCollectionRec>,
}

impl Manifest {
    fn contents(&self) -> Contents {
        Contents {
            accounts: self.accounts.len(),
            keys: self.keys.len(),
            drafts: self.drafts.len(),
            attachments: self.drafts.iter().map(|d| d.attachments.len()).sum(),
            outbox: self.outbox.len(),
            dav_items: self.collections.iter().map(|c| c.items.len()).sum(),
            skipped: 0,
        }
    }
}

/// Binärteil, in den Schlüssel, Anhänge und Rohnachrichten geschrieben werden.
struct Blobs(Zeroizing<Vec<u8>>);

impl Blobs {
    fn put(&mut self, b: &[u8]) -> Blob {
        let off = self.0.len() as u64;
        self.0.extend_from_slice(b);
        Blob {
            off,
            len: b.len() as u64,
        }
    }
}

fn get(blobs: &[u8], b: Blob) -> Result<&[u8]> {
    let start = usize::try_from(b.off).map_err(|_| Error::BackupFormat)?;
    let len = usize::try_from(b.len).map_err(|_| Error::BackupFormat)?;
    let end = start.checked_add(len).ok_or(Error::BackupFormat)?;
    blobs.get(start..end).ok_or(Error::BackupFormat)
}

// ---------------------------------------------------------------------------
// Wiederherstellungsgeheimnis

/// Ist ein Wiederherstellungsgeheimnis eingerichtet?
pub fn has_secret(conn: &Connection) -> Result<bool> {
    Ok(setting(conn, SECRET_KEY)?.is_some())
}

/// Erzeugt ein neues Wiederherstellungsgeheimnis und hinterlegt es im
/// Tresor, damit weitere Sicherungen ohne erneute Eingabe möglich sind.
/// Es wird nur hier einmal zurückgegeben; ältere Sicherungen bleiben mit
/// ihrem bisherigen Geheimnis lesbar.
pub fn new_secret(conn: &Connection) -> Result<Zeroizing<String>> {
    let s = tresor::backup::new_secret().map_err(|_| Error::Encryption)?;
    conn.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2)
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        params![SECRET_KEY, s.as_str()],
    )?;
    Ok(s)
}

/// Vorschlag für den Dateinamen, z. B. `Sicherung-2026-12-10.smcsicherung`.
pub fn file_name(now: i64, tz: &jiff::tz::TimeZone) -> String {
    let date = jiff::Timestamp::from_second(now)
        .map(|t| tz.to_datetime(t).date().to_string())
        .unwrap_or_default();
    format!("Sicherung-{date}.{EXTENSION}")
}

/// Zeitpunkt der letzten Sicherung (Unix-Sekunden).
pub fn last_backup(conn: &Connection) -> Result<Option<i64>> {
    Ok(setting(conn, LAST_KEY)?.and_then(|v| v.parse().ok()))
}

fn setting(conn: &Connection, key: &str) -> Result<Option<Zeroizing<String>>> {
    Ok(conn
        .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
            r.get::<_, String>(0)
        })
        .optional()?
        .map(Zeroizing::new))
}

// ---------------------------------------------------------------------------
// Sichern

/// Erstellt eine verschlüsselte Sicherung mit dem hinterlegten Geheimnis.
pub fn create(conn: &Connection, now: i64) -> Result<(Vec<u8>, Contents)> {
    let secret = setting(conn, SECRET_KEY)?.ok_or(Error::InvalidInput(
        "Zuerst ein Wiederherstellungsgeheimnis einrichten",
    ))?;
    let (plain, contents) = export(conn, now)?;
    let sealed = tresor::backup::seal(&secret, &plain).map_err(|e| match e {
        tresor::Error::InvalidValue(m) => Error::InvalidInput(m),
        _ => Error::Encryption,
    })?;
    conn.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2)
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        params![LAST_KEY, now.to_string()],
    )?;
    Ok((sealed, contents))
}

fn export(conn: &Connection, now: i64) -> Result<(Zeroizing<Vec<u8>>, Contents)> {
    let mut blobs = Blobs(Zeroizing::new(Vec::new()));

    let accounts = collect(
        conn,
        "SELECT id, name, email, username, imap_host, imap_port, imap_security,
                smtp_host, smtp_port, smtp_security, signature, sync_minutes
         FROM accounts ORDER BY created, id",
        |r| {
            Ok(AccountRec {
                id: r.get(0)?,
                name: r.get(1)?,
                email: r.get(2)?,
                username: r.get(3)?,
                imap_host: r.get(4)?,
                imap_port: r.get(5)?,
                imap_security: r.get(6)?,
                smtp_host: r.get(7)?,
                smtp_port: r.get(8)?,
                smtp_security: r.get(9)?,
                signature: r.get(10)?,
                sync_minutes: r.get(11)?,
            })
        },
    )?;

    let raw_keys = collect(
        conn,
        "SELECT account_id, secret, data FROM pgp_keys ORDER BY imported, fingerprint",
        |r| {
            Ok((
                r.get::<_, Option<String>>(0)?,
                r.get::<_, bool>(1)?,
                Zeroizing::new(r.get::<_, Vec<u8>>(2)?),
            ))
        },
    )?;
    let keys = raw_keys
        .iter()
        .map(|(a, s, d)| KeyRec {
            account_id: a.clone(),
            secret: *s,
            data: blobs.put(d),
        })
        .collect();

    let draft_rows = collect(
        conn,
        "SELECT id, account_id, to_addrs, cc_addrs, bcc_addrs, subject, body, html,
                encrypt, sign, protected, in_reply_to, refs, created, updated
         FROM drafts
         WHERE id NOT IN (SELECT draft_id FROM draft_origins WHERE changed = 0)
         ORDER BY id",
        |r| {
            Ok((
                r.get::<_, i64>(0)?,
                DraftRec {
                    account_id: r.get(1)?,
                    to: r.get(2)?,
                    cc: r.get(3)?,
                    bcc: r.get(4)?,
                    subject: r.get(5)?,
                    body: r.get(6)?,
                    html: r.get(7)?,
                    encrypt: r.get(8)?,
                    sign: r.get(9)?,
                    protected: r.get(10)?,
                    in_reply_to: r.get(11)?,
                    refs: r.get(12)?,
                    created: r.get(13)?,
                    updated: r.get(14)?,
                    attachments: Vec::new(),
                },
            ))
        },
    )?;
    let mut drafts = Vec::with_capacity(draft_rows.len());
    for (id, mut d) in draft_rows {
        let atts = collect(
            conn,
            &format!(
                "SELECT name, mime, data FROM compose_attachments WHERE draft_id = {id} ORDER BY id"
            ),
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    Zeroizing::new(r.get::<_, Vec<u8>>(2)?),
                ))
            },
        )?;
        d.attachments = atts
            .iter()
            .map(|(name, mime, data)| AttachmentRec {
                name: name.clone(),
                mime: mime.clone(),
                data: blobs.put(data),
            })
            .collect();
        drafts.push(d);
    }

    // Postausgang: alles, was noch nicht angenommen wurde.
    let out_rows = collect(
        conn,
        "SELECT account_id, raw, env_from, env_to, subject, created
         FROM outbox WHERE status <> 'accepted' ORDER BY id",
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                Zeroizing::new(r.get::<_, Vec<u8>>(1)?),
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, i64>(5)?,
            ))
        },
    )?;
    let outbox = out_rows
        .iter()
        .map(|(a, raw, f, t, s, c)| OutboxRec {
            account_id: a.clone(),
            raw: blobs.put(raw),
            env_from: f.clone(),
            env_to: t.clone(),
            subject: s.clone(),
            created: *c,
        })
        .collect();

    let dav_accounts = collect(
        conn,
        "SELECT id, name, url, username, local, active, sync_minutes
         FROM dav_accounts ORDER BY created, id",
        |r| {
            Ok(DavAccountRec {
                id: r.get(0)?,
                name: r.get(1)?,
                url: r.get(2)?,
                username: r.get(3)?,
                local: r.get(4)?,
                active: r.get(5)?,
                sync_minutes: r.get(6)?,
            })
        },
    )?;

    // Sammlungen: alle (damit Zuordnung und Auswahl erhalten bleiben).
    // Einträge: nur auf diesem Gerät, ausstehende Änderungen und Konflikte.
    let coll_rows = collect(
        conn,
        "SELECT c.id, c.account_id, c.kind, c.href, c.name, c.color, c.enabled, a.local
         FROM dav_collections c JOIN dav_accounts a ON a.id = c.account_id ORDER BY c.id",
        |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, bool>(7)?,
                DavCollectionRec {
                    account_id: r.get(1)?,
                    kind: r.get(2)?,
                    href: r.get(3)?,
                    name: r.get(4)?,
                    color: r.get(5)?,
                    enabled: r.get(6)?,
                    items: Vec::new(),
                },
            ))
        },
    )?;
    let mut collections = Vec::with_capacity(coll_rows.len());
    for (id, local, mut c) in coll_rows {
        let filter = if local {
            ""
        } else {
            " AND (pending IS NOT NULL OR conflict_raw IS NOT NULL)"
        };
        c.items = collect(
            conn,
            &format!(
                "SELECT href, etag, raw, title, subtitle, start_at, end_at, recurring,
                        conflict_raw, pending, base_raw, pending_error, server_gone
                 FROM dav_items WHERE collection_id = {id}{filter} ORDER BY id"
            ),
            |r| {
                Ok(DavItemRec {
                    href: r.get(0)?,
                    etag: r.get(1)?,
                    raw: r.get(2)?,
                    title: r.get(3)?,
                    subtitle: r.get(4)?,
                    start_at: r.get(5)?,
                    end_at: r.get(6)?,
                    recurring: r.get(7)?,
                    conflict_raw: r.get(8)?,
                    pending: r.get(9)?,
                    base_raw: r.get(10)?,
                    pending_error: r.get(11)?,
                    server_gone: r.get(12)?,
                })
            },
        )?;
        collections.push(c);
    }

    let manifest = Manifest {
        format: FORMAT,
        created: now,
        accounts,
        keys,
        drafts,
        outbox,
        dav_accounts,
        collections,
    };
    let contents = manifest.contents();
    let json = Zeroizing::new(serde_json::to_vec(&manifest).map_err(|_| Error::BackupFormat)?);
    let len = u32::try_from(json.len()).map_err(|_| Error::BackupFormat)?;
    let mut out = Zeroizing::new(Vec::with_capacity(4 + json.len() + blobs.0.len()));
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&json);
    out.extend_from_slice(&blobs.0);
    Ok((out, contents))
}

fn collect<T>(
    conn: &Connection,
    sql: &str,
    f: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
) -> Result<Vec<T>> {
    let mut st = conn.prepare(sql)?;
    let v = st.query_map([], f)?.collect::<rusqlite::Result<_>>()?;
    Ok(v)
}

// ---------------------------------------------------------------------------
// Wiederherstellen

/// Öffnet eine Sicherung und übernimmt ihren Inhalt. Vorhandene Daten werden
/// nie überschrieben; schon vorhandene Einträge zählen als übersprungen.
/// Alles oder nichts: bei einem Fehler bleibt der Tresor unverändert.
pub fn restore(conn: &mut Connection, secret: &str, data: &[u8], now: i64) -> Result<Contents> {
    let plain = tresor::backup::open(secret, data).map_err(|e| match e {
        tresor::Error::WrongPassword => Error::BackupSecret,
        tresor::Error::InvalidValue(m) => Error::InvalidInput(m),
        _ => Error::BackupFormat,
    })?;
    if plain.len() < 4 {
        return Err(Error::BackupFormat);
    }
    let len = u32::from_le_bytes([plain[0], plain[1], plain[2], plain[3]]) as usize;
    let json = plain.get(4..4 + len).ok_or(Error::BackupFormat)?;
    let blobs = &plain[4 + len..];
    let m: Manifest = serde_json::from_slice(json).map_err(|_| Error::BackupFormat)?;
    if m.format != FORMAT {
        return Err(Error::BackupFormat);
    }

    let mut done = Contents::default();
    let tx = conn.transaction()?;
    // Konten: gleiche Kennung, sonst gleiche Adresse und gleicher Server.
    let mut account_map = std::collections::HashMap::new();
    for a in &m.accounts {
        let existing: Option<String> = tx
            .query_row(
                "SELECT id FROM accounts WHERE id = ?1
                 UNION ALL
                 SELECT id FROM accounts WHERE lower(email) = lower(?2) AND lower(username) = lower(?3) AND lower(imap_host) = lower(?4)
                 LIMIT 1",
                params![a.id, a.email, a.username, a.imap_host],
                |r| r.get(0),
            )
            .optional()?;
        let id = match existing {
            Some(id) => {
                done.skipped += 1;
                id
            }
            None => {
                let new = crate::account::NewAccount {
                    name: a.name.clone(),
                    email: a.email.clone(),
                    username: a.username.clone(),
                    imap: crate::account::Server {
                        host: a.imap_host.clone(),
                        port: u16::try_from(a.imap_port).map_err(|_| Error::BackupFormat)?,
                        security: crate::account::Security::parse(&a.imap_security)?,
                    },
                    smtp: crate::account::Server {
                        host: a.smtp_host.clone(),
                        port: u16::try_from(a.smtp_port).map_err(|_| Error::BackupFormat)?,
                        security: crate::account::Security::parse(&a.smtp_security)?,
                    },
                }
                .validate()?;
                // Bisherige Kennung, damit gespeicherte Passwörter im
                // Schlüsselbund wieder passen; sonst eine neue.
                let acc = match crate::account::create_with_id(&tx, &a.id, new.clone()) {
                    Ok(acc) => acc,
                    Err(Error::InvalidInput(_)) => crate::account::create(&tx, new)?,
                    Err(e) => return Err(e),
                };
                crate::account::set_signature(&tx, &acc.id, &a.signature)?;
                if crate::account::set_sync_minutes(&tx, &acc.id, a.sync_minutes as u32).is_err() {
                    // Ungültiger Takt: Standard behalten.
                }
                done.accounts += 1;
                acc.id
            }
        };
        account_map.insert(a.id.clone(), id);
    }
    let map_account = |id: &str| account_map.get(id).cloned().ok_or(Error::BackupFormat);

    // Schlüssel über den normalen Import (prüft Format und Zuordnung).
    for k in &m.keys {
        let account = match (&k.account_id, k.secret) {
            (Some(a), _) => Some(map_account(a)?),
            (None, true) => return Err(Error::BackupFormat),
            (None, false) => None,
        };
        let data = get(blobs, k.data)?;
        let res = crate::openpgp::keystore::import_tx(&tx, data, account.as_deref(), now)?;
        for r in res {
            if r.action == crate::openpgp::keystore::ImportAction::Added {
                done.keys += 1;
            } else {
                // Schon vorhanden, zusammengeführt oder einem anderen Konto
                // zugeordnet: bestehende Zuordnung bleibt.
                done.skipped += 1;
            }
        }
    }

    for d in &m.drafts {
        let account = map_account(&d.account_id)?;
        let exists: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM drafts WHERE account_id = ?1 AND created = ?2
                            AND subject = ?3 AND body = ?4)",
            params![account, d.created, d.subject, d.body],
            |r| r.get(0),
        )?;
        if exists {
            done.skipped += 1;
            continue;
        }
        if d.attachments.len() > crate::drafts::MAX_COMPOSE_ATTACHMENTS {
            return Err(Error::BackupFormat);
        }
        // Bezüge auf Nachrichten (reply_to, forward_of) gelten nur im
        // alten Tresor und entfallen; In-Reply-To/References bleiben.
        tx.execute(
            "INSERT INTO drafts (account_id, to_addrs, cc_addrs, bcc_addrs, subject, body, html,
                                 encrypt, sign, protected, in_reply_to, refs, created, updated)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            params![
                account,
                d.to,
                d.cc,
                d.bcc,
                d.subject,
                d.body,
                d.html.as_deref().map(crate::html::sanitize).transpose()?,
                d.encrypt,
                d.sign,
                d.protected,
                d.in_reply_to,
                d.refs,
                d.created,
                d.updated
            ],
        )?;
        let draft_id = tx.last_insert_rowid();
        done.drafts += 1;
        for a in &d.attachments {
            tx.execute(
                "INSERT INTO compose_attachments (account_id, draft_id, name, mime, data)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![account, draft_id, a.name, a.mime, get(blobs, a.data)?],
            )?;
            done.attachments += 1;
        }
    }

    for o in &m.outbox {
        let account = map_account(&o.account_id)?;
        let raw = get(blobs, o.raw)?;
        let exists: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM outbox WHERE account_id = ?1 AND raw = ?2)",
            params![account, raw],
            |r| r.get(0),
        )?;
        if exists {
            done.skipped += 1;
            continue;
        }
        tx.execute(
            "INSERT INTO outbox (account_id, raw, env_from, env_to, subject, status, error, created)
             VALUES (?1, ?2, ?3, ?4, ?5, 'unclear', ?6, ?7)",
            params![account, raw, o.env_from, o.env_to, o.subject, RESTORED_NOTE, o.created],
        )?;
        done.outbox += 1;
    }

    // DAV-Konten: gleiche Kennung, gleiche Adresse und Benutzer, oder das
    // eine Konto „Auf diesem Gerät“.
    let mut dav_map = std::collections::HashMap::new();
    for a in &m.dav_accounts {
        let existing: Option<String> = tx
            .query_row(
                "SELECT id FROM dav_accounts WHERE id = ?1
                 UNION ALL
                 SELECT id FROM dav_accounts WHERE (?4 AND local = 1) OR (NOT ?4 AND url = ?2 AND username = ?3)
                 LIMIT 1",
                params![a.id, a.url, a.username, a.local],
                |r| r.get(0),
            )
            .optional()?;
        let id = match existing {
            Some(id) => id,
            None => {
                if !a.local {
                    // Nur gültige Serveradressen übernehmen (gleiche Prüfung wie beim Anlegen).
                    crate::dav::client::parse_base(&a.url)?;
                }
                let id = crate::account::new_id();
                tx.execute(
                    "INSERT INTO dav_accounts (id, name, url, username, local, active)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![id, a.name, a.url, a.username, a.local, a.active],
                )?;
                let _ = tx.execute(
                    "UPDATE dav_accounts SET sync_minutes = ?2 WHERE id = ?1",
                    params![id, a.sync_minutes],
                );
                id
            }
        };
        dav_map.insert(a.id.clone(), id);
    }

    for c in &m.collections {
        let account = dav_map.get(&c.account_id).ok_or(Error::BackupFormat)?;
        if c.kind != "calendar" && c.kind != "addressbook" {
            return Err(Error::BackupFormat);
        }
        let existing: Option<i64> = tx
            .query_row(
                "SELECT id FROM dav_collections WHERE account_id = ?1 AND href = ?2",
                params![account, c.href],
                |r| r.get(0),
            )
            .optional()?;
        let coll = match existing {
            Some(id) => id,
            None => {
                tx.execute(
                    "INSERT INTO dav_collections (account_id, kind, href, name, color, enabled)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![account, c.kind, c.href, c.name, c.color, c.enabled],
                )?;
                tx.last_insert_rowid()
            }
        };
        for i in &c.items {
            if let Some(p) = &i.pending
                && !matches!(p.as_str(), "create" | "update" | "delete")
            {
                return Err(Error::BackupFormat);
            }
            let n = tx.execute(
                "INSERT OR IGNORE INTO dav_items (collection_id, href, etag, raw, title, subtitle,
                     start_at, end_at, recurring, conflict_raw, pending, base_raw, pending_error, server_gone)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                params![
                    coll,
                    i.href,
                    i.etag,
                    i.raw,
                    i.title,
                    i.subtitle,
                    i.start_at,
                    i.end_at,
                    i.recurring,
                    i.conflict_raw,
                    i.pending,
                    i.base_raw,
                    i.pending_error,
                    i.server_gone
                ],
            )?;
            if n == 1 {
                done.dav_items += 1;
            } else {
                done.skipped += 1;
            }
        }
    }
    tx.commit()?;
    Ok(done)
}
