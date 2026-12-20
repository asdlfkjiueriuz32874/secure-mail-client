//! Konfiguration vom Relay (Schema `smc-config.v1`, `GET /v1/config`).
//!
//! Vertrauensgrenze: Die Antwort kommt vom Relay des Nutzers, wird aber wie
//! jede fremde Eingabe geprüft (gleiche Regeln wie bei manueller
//! Einrichtung). Passwörter bleiben im Arbeitsspeicher (`Zeroizing`) und
//! gehen nur in den Schlüsselbund. Welche Einträge vom Relay stammen, steht
//! im Tresor (`settings`, Schlüssel `relay_managed`); diese Einträge sind
//! schreibgeschützt.
//!
//! Remote-Wipe (`smc-config.v2`, Feature 40): Statt einer Config kann der
//! Relay eine Wipe-Anweisung liefern. Gelöscht wird nur auf eine vollständig
//! geprüfte Anweisung; alles andere (andere Version, Felder, Werte) ist ein
//! Fehler und löscht nichts.

use std::collections::BTreeMap;

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::account::{NewAccount, Security, Server};
use crate::error::{Error, Result};

/// Schema-Version.
pub const VERSION: u32 = 1;
/// Schema-Version mit Aliasen je Konto (`smc-config.v3`, #152): wie
/// Version 1 plus optionales Feld `aliases`. In Version 1 sind Aliase ein
/// Fehler.
pub const ALIAS_VERSION: u32 = 3;
const MAX_ENTRIES: usize = 20;
const MAX_PASSWORD: usize = 1024;
const MANAGED_KEY: &str = "relay_managed";

/// Passwort, das nach dem Einlesen überschrieben wird.
struct Secret(Zeroizing<String>);

impl<'de> Deserialize<'de> for Secret {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        String::deserialize(d).map(|s| Secret(Zeroizing::new(s)))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawServer {
    host: String,
    port: u16,
    security: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAccount {
    id: String,
    name: String,
    email: String,
    username: String,
    password: Secret,
    imap: RawServer,
    smtp: RawServer,
    #[serde(default)]
    aliases: Option<Vec<RawAlias>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAlias {
    email: String,
    #[serde(default)]
    name: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDav {
    id: String,
    name: String,
    url: String,
    username: String,
    password: Secret,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    version: u32,
    #[serde(default, deserialize_with = "null_as_empty")]
    accounts: Vec<RawAccount>,
    #[serde(default, deserialize_with = "null_as_empty")]
    dav: Vec<RawDav>,
}

/// Fehlende Liste oder `null` gilt als leer: Der Relay (Go) schreibt eine
/// nicht angegebene Liste als `null` (Issue #95).
fn null_as_empty<'de, D, T>(d: D) -> std::result::Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(Option::<Vec<T>>::deserialize(d)?.unwrap_or_default())
}

/// Geprüftes Mailkonto aus der Konfiguration.
pub struct ManagedAccount {
    pub id: String,
    pub account: NewAccount,
    pub password: Zeroizing<String>,
    /// Geprüfte Aliase (Adresse, Anzeigename); leer in Version 1.
    pub aliases: Vec<(String, Option<String>)>,
}

/// Geprüfter DAV-Server aus der Konfiguration.
pub struct ManagedDav {
    pub id: String,
    pub name: String,
    pub url: url::Url,
    pub username: String,
    pub password: Zeroizing<String>,
}

/// Geprüfte Konfiguration.
pub struct ClientConfig {
    pub accounts: Vec<ManagedAccount>,
    pub dav: Vec<ManagedDav>,
}

impl std::fmt::Debug for ClientConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientConfig")
            .field("accounts", &self.accounts.len())
            .field("dav", &self.dav.len())
            .finish()
    }
}

fn check_id(id: &str, seen: &mut Vec<String>) -> Result<()> {
    if id.is_empty()
        || id.len() > 64
        || !id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err(Error::InvalidInput("Relay-Konfiguration: ungültige id"));
    }
    if seen.iter().any(|s| s == id) {
        return Err(Error::InvalidInput("Relay-Konfiguration: id doppelt"));
    }
    seen.push(id.to_owned());
    Ok(())
}

fn check_password(p: &str) -> Result<()> {
    if p.is_empty() || p.len() > MAX_PASSWORD || p.chars().any(char::is_control) {
        return Err(Error::InvalidInput(
            "Relay-Konfiguration: Passwort fehlt oder ist ungültig",
        ));
    }
    Ok(())
}

/// Aliase eines Kontos (nur Version 3): gleiche Regeln wie beim Relay.
fn check_aliases(
    version: u32,
    account_email: &str,
    raw: Option<Vec<RawAlias>>,
) -> Result<Vec<(String, Option<String>)>> {
    let Some(raw) = raw else {
        return Ok(Vec::new());
    };
    let bad = || Error::InvalidInput("Relay-Konfiguration: ungültige Aliase");
    if version != ALIAS_VERSION || raw.len() > crate::aliases::MAX_ALIASES {
        return Err(bad());
    }
    let mut v: Vec<(String, Option<String>)> = Vec::with_capacity(raw.len());
    for al in raw {
        // Leerer Name gilt beim Relay als „nicht angegeben“.
        let name = al.name.filter(|n| !n.is_empty());
        let (e, n) = crate::aliases::validate(&al.email, name.as_deref()).map_err(|_| bad())?;
        if e.eq_ignore_ascii_case(account_email)
            || v.iter().any(|(x, _)| x.eq_ignore_ascii_case(&e))
        {
            return Err(bad());
        }
        v.push((e, n));
    }
    Ok(v)
}

fn server(s: RawServer) -> Result<Server> {
    Ok(Server {
        host: s.host,
        port: s.port,
        security: Security::parse(&s.security)?,
    })
}

/// Liest und prüft die Antwort des Relays.
pub fn parse(data: &[u8]) -> Result<ClientConfig> {
    if data.len() > 256 * 1024 {
        return Err(Error::InvalidInput("Relay-Konfiguration ist zu groß"));
    }
    let raw: Raw = serde_json::from_slice(data)
        .map_err(|_| Error::InvalidInput("Relay-Konfiguration ist ungültig (smc-config.v1)"))?;
    if raw.version != VERSION && raw.version != ALIAS_VERSION {
        return Err(Error::InvalidInput(
            "Relay-Konfiguration hat eine unbekannte Version",
        ));
    }
    if raw.accounts.is_empty() && raw.dav.is_empty() {
        return Err(Error::InvalidInput("Relay-Konfiguration ist leer"));
    }
    if raw.accounts.len() > MAX_ENTRIES || raw.dav.len() > MAX_ENTRIES {
        return Err(Error::InvalidInput(
            "Relay-Konfiguration hat zu viele Einträge",
        ));
    }
    let mut seen = Vec::new();
    let mut accounts = Vec::new();
    for a in raw.accounts {
        check_id(&a.id, &mut seen)?;
        check_password(&a.password.0)?;
        let account = NewAccount {
            name: a.name,
            email: a.email,
            username: a.username,
            imap: server(a.imap)?,
            smtp: server(a.smtp)?,
        }
        .validate()?;
        let aliases = check_aliases(raw.version, &account.email, a.aliases)?;
        accounts.push(ManagedAccount {
            id: a.id,
            account,
            password: a.password.0,
            aliases,
        });
    }
    let mut dav = Vec::new();
    for d in raw.dav {
        check_id(&d.id, &mut seen)?;
        check_password(&d.password.0)?;
        crate::dav::store::validate(&d.name, &d.username)?;
        let url = crate::dav::client::parse_base(&d.url)?;
        dav.push(ManagedDav {
            id: d.id,
            name: d.name.trim().to_owned(),
            url,
            username: d.username.trim().to_owned(),
            password: d.password.0,
        });
    }
    Ok(ClientConfig { accounts, dav })
}

// ------------------------------------------------------------ Remote-Wipe

/// Schema-Version der Wipe-Anweisung (`smc-config.v2`).
pub const WIPE_VERSION: u32 = 2;

/// Umfang eines Remote-Wipe.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WipeScope {
    /// Nur die vom Relay bereitgestellten Mail- und DAV-Konten.
    Managed,
    /// Alle Konten, Relay-Token und der Tresor mit allen lokalen Daten.
    All,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawWipeDetail {
    scope: WipeScope,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawWipe {
    version: u32,
    wipe: RawWipeDetail,
}

#[derive(Deserialize)]
struct RawVersion {
    version: u32,
}

/// Antwort von `GET /v1/config`: Config oder Wipe-Anweisung.
#[derive(Debug)]
pub enum Fetched {
    Config(ClientConfig),
    /// Klartext-Anweisung (`smc-config.v2`, nur [`parse_any`]); aktuelle
    /// Clients führen sie nicht mehr aus (#184).
    Wipe(WipeScope),
    /// Versiegelte Anweisung mit Einmal-Kennung (#184, Relay #29).
    SealedWipe(WipeOrder),
}

/// Versiegelte Wipe-Anweisung: Umfang, Einmal-Kennung, Ausstellungszeit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WipeOrder {
    pub scope: WipeScope,
    /// 16–64 Zeichen `A-Z a-z 0-9 - _`; jede Kennung wird nur einmal
    /// ausgeführt (Protokoll in `fernloeschung.json`).
    pub id: String,
    /// Unix-Zeit in Sekunden (vom Betreiber beim Versiegeln gesetzt).
    pub issued: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSealedWipe {
    version: u32,
    wipe: RawWipeDetail,
    id: String,
    issued: i64,
}

/// Höchstens so weit in der Zukunft darf `issued` liegen (Uhrabweichung).
pub const WIPE_FUTURE_SKEW: i64 = 24 * 60 * 60;

fn valid_wipe_id(id: &str) -> bool {
    (16..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn parse_sealed_wipe(plain: &[u8], now: i64) -> Result<WipeOrder> {
    let bad = || Error::InvalidInput("Wipe-Anweisung des Relays ist ungültig (smc-config.v2)");
    let w: RawSealedWipe = serde_json::from_slice(plain).map_err(|_| bad())?;
    if w.version != WIPE_VERSION || !valid_wipe_id(&w.id) || w.issued <= 0 {
        return Err(bad());
    }
    if w.issued > now + WIPE_FUTURE_SKEW {
        return Err(Error::InvalidInput(
            "Wipe-Anweisung des Relays liegt in der Zukunft",
        ));
    }
    Ok(WipeOrder {
        scope: w.wipe.scope,
        id: w.id,
        issued: w.issued,
    })
}

/// Liest die Antwort des Relays: Version 1 ist eine Config (`parse`),
/// Version 2 eine Wipe-Anweisung. Alles andere ist ein Fehler.
pub fn parse_any(data: &[u8]) -> Result<Fetched> {
    if data.len() > 256 * 1024 {
        return Err(Error::InvalidInput("Relay-Konfiguration ist zu groß"));
    }
    let v: RawVersion = serde_json::from_slice(data)
        .map_err(|_| Error::InvalidInput("Relay-Konfiguration ist ungültig (smc-config.v1)"))?;
    match v.version {
        VERSION | ALIAS_VERSION => parse(data).map(Fetched::Config),
        WIPE_VERSION => {
            let w: RawWipe = serde_json::from_slice(data).map_err(|_| {
                Error::InvalidInput("Wipe-Anweisung des Relays ist ungültig (smc-config.v2)")
            })?;
            debug_assert_eq!(w.version, WIPE_VERSION);
            Ok(Fetched::Wipe(w.wipe.scope))
        }
        _ => Err(Error::InvalidInput(
            "Relay-Konfiguration hat eine unbekannte Version",
        )),
    }
}

// ------------------------------------------- Verschlüsselte Config (#169)

/// Schema-Version der verschlüsselten Config (`smc-config.v4`, Relay #24).
pub const SEALED_VERSION: u32 = 4;
/// Schlüsselableitung und Chiffre.
pub const SEALED_ALG: &str = "hkdf-sha256+xchacha20poly1305";
const SEALED_INFO: &[u8] = b"smc-config.v4 key";
const SEALED_AAD: &[u8] = b"smc-config.v4";
const SEALED_SALT: usize = 32;
const SEALED_NONCE: usize = 24;
const SEALED_TAG: usize = 16;
const TOKEN_BYTES: usize = 32;
/// Höchstgröße der verschlüsselten Antwort (wie `relay::fetch_config`).
const MAX_SEALED: usize = 256 * 1024 + 16 * 1024;

/// Verschlüsselte Config (`smc-config.v4`): Der Relay liefert sie, kann sie
/// aber nicht lesen. Schlüssel = HKDF-SHA256(Token, salt,
/// "smc-config.v4 key"), Chiffre XChaCha20-Poly1305 mit AAD
/// "smc-config.v4". Unbekannte Felder oder Werte sind ein Fehler.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSealed {
    version: u32,
    encrypted: bool,
    alg: String,
    salt: String,
    nonce: String,
    ciphertext: String,
}

/// Entschlüsselt eine `smc-config.v4` mit dem Relay-Token. Gibt den
/// Klartext (eine Config nach `smc-config.v1`/`v3`) zurück.
pub fn open_sealed(data: &[u8], token: &str) -> Result<Zeroizing<Vec<u8>>> {
    use base64::Engine as _;
    use chacha20poly1305::aead::{Aead, KeyInit, Payload};
    const BAD: Error =
        Error::InvalidInput("Verschlüsselte Relay-Konfiguration ist ungültig (smc-config.v4)");
    if data.len() > MAX_SEALED {
        return Err(Error::InvalidInput("Relay-Konfiguration ist zu groß"));
    }
    let raw: RawSealed = serde_json::from_slice(data).map_err(|_| BAD)?;
    if raw.version != SEALED_VERSION || !raw.encrypted || raw.alg != SEALED_ALG {
        return Err(BAD);
    }
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let salt = b64.decode(&raw.salt).map_err(|_| BAD)?;
    let nonce = b64.decode(&raw.nonce).map_err(|_| BAD)?;
    let ct = b64.decode(&raw.ciphertext).map_err(|_| BAD)?;
    if salt.len() != SEALED_SALT
        || nonce.len() != SEALED_NONCE
        || ct.len() <= SEALED_TAG
        || ct.len() > 256 * 1024 + SEALED_TAG
    {
        return Err(BAD);
    }
    let ikm = Zeroizing::new(
        b64.decode(token.trim())
            .map_err(|_| Error::InvalidInput("Relay-Token hat nicht das erwartete Format"))?,
    );
    if ikm.len() != TOKEN_BYTES {
        return Err(Error::InvalidInput(
            "Relay-Token hat nicht das erwartete Format",
        ));
    }
    let mut key = Zeroizing::new([0u8; 32]);
    hkdf::Hkdf::<sha2::Sha256>::new(Some(&salt), &ikm)
        .expand(SEALED_INFO, key.as_mut())
        .map_err(|_| BAD)?;
    let cipher =
        chacha20poly1305::XChaCha20Poly1305::new(chacha20poly1305::Key::from_slice(key.as_ref()));
    let plain = cipher
        .decrypt(
            chacha20poly1305::XNonce::from_slice(&nonce),
            Payload {
                msg: &ct,
                aad: SEALED_AAD,
            },
        )
        .map_err(|_| {
            Error::InvalidInput(
                "Relay-Konfiguration lässt sich mit diesem Token nicht entschlüsseln",
            )
        })?;
    Ok(Zeroizing::new(plain))
}

/// Liest die Antwort des Relays mit dem Token. Nur `smc-config.v4` wird
/// angenommen (#184, Entscheidung Andreas 2026-12-20): Klartext-Configs
/// (v1/v3) und Klartext-Wipe (v2) sind abgelehnt, damit ein Relay oder
/// TLS-Endpunkt nicht auf ungeschützte Formate zurückfallen kann. Der
/// entschlüsselte Inhalt ist eine Config (v1/v3) oder eine Wipe-Anweisung
/// mit Einmal-Kennung ([`WipeOrder`]).
pub fn parse_fetched(data: &[u8], token: &str) -> Result<Fetched> {
    parse_fetched_at(data, token, now_unix())
}

/// Wie [`parse_fetched`] mit vorgegebener Zeit (Tests).
pub fn parse_fetched_at(data: &[u8], token: &str, now: i64) -> Result<Fetched> {
    if data.len() > MAX_SEALED {
        return Err(Error::InvalidInput("Relay-Konfiguration ist zu groß"));
    }
    let v: RawVersion = serde_json::from_slice(data)
        .map_err(|_| Error::InvalidInput("Relay-Konfiguration ist ungültig (smc-config.v1)"))?;
    if v.version != SEALED_VERSION {
        return Err(Error::InvalidInput(
            "Der Relay liefert die Konfiguration unverschlüsselt; angenommen wird nur smc-config.v4",
        ));
    }
    let plain = open_sealed(data, token)?;
    let inner: RawVersion = serde_json::from_slice(&plain)
        .map_err(|_| Error::InvalidInput("Relay-Konfiguration ist ungültig (smc-config.v1)"))?;
    match inner.version {
        VERSION | ALIAS_VERSION => parse(&plain).map(Fetched::Config),
        WIPE_VERSION => parse_sealed_wipe(&plain, now).map(Fetched::SealedWipe),
        _ => Err(Error::InvalidInput(
            "Verschlüsselte Relay-Konfiguration enthält keine Config",
        )),
    }
}

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or_default()
}

/// Ist die Antwort verschlüsselt (`smc-config.v4`)?
pub fn is_sealed(data: &[u8]) -> bool {
    serde_json::from_slice::<RawVersion>(data).is_ok_and(|v| v.version == SEALED_VERSION)
}

/// Lokale Kennungen der zu löschenden Mail- und DAV-Konten.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WipeTargets {
    pub accounts: Vec<String>,
    pub dav: Vec<String>,
}

/// Was ein Wipe im Umfang `scope` löscht. `managed`: nur die Zuordnungen,
/// deren lokale Konten noch bestehen; `all`: alle Mail- und DAV-Konten
/// (ohne das Konto für Daten nur auf diesem Gerät, das mit dem Tresor geht).
pub fn wipe_targets(conn: &Connection, scope: WipeScope) -> Result<WipeTargets> {
    let all_acc: Vec<String> = crate::account::list(conn)?
        .into_iter()
        .map(|a| a.id)
        .collect();
    let all_dav: Vec<String> = crate::dav::store::list_accounts(conn)?
        .into_iter()
        .map(|a| a.id)
        .collect();
    Ok(match scope {
        WipeScope::All => WipeTargets {
            accounts: all_acc,
            dav: all_dav,
        },
        WipeScope::Managed => {
            let m = managed(conn)?;
            WipeTargets {
                accounts: m
                    .accounts
                    .values()
                    .filter(|id| all_acc.contains(id))
                    .cloned()
                    .collect(),
                dav: m
                    .dav
                    .values()
                    .filter(|id| all_dav.contains(id))
                    .cloned()
                    .collect(),
            }
        }
    })
}

/// Entfernt Zuordnungen, deren lokale Konten nicht mehr bestehen (nach
/// einem Wipe). Gibt zurück, wie viele entfernt wurden.
pub fn prune_managed(conn: &Connection) -> Result<usize> {
    let mut m = managed(conn)?;
    let acc: Vec<String> = crate::account::list(conn)?
        .into_iter()
        .map(|a| a.id)
        .collect();
    let dav: Vec<String> = crate::dav::store::list_accounts(conn)?
        .into_iter()
        .map(|a| a.id)
        .collect();
    let before = m.accounts.len() + m.dav.len();
    m.accounts.retain(|_, v| acc.contains(v));
    m.dav.retain(|_, v| dav.contains(v));
    let removed = before - m.accounts.len() - m.dav.len();
    if removed > 0 {
        save_managed(conn, &m)?;
    }
    Ok(removed)
}

/// Eintrag im Wipe-Protokoll (`fernloeschung.json` im Konfigurationsordner,
/// außerhalb des Tresors, damit er ein `all` überdauert). Nur Zeitpunkt,
/// Umfang und Anzahlen, nie Namen, Adressen oder Inhalte.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WipeRecord {
    /// Unix-Zeit in Sekunden.
    pub at: i64,
    pub scope: WipeScope,
    pub accounts: u32,
    pub dav: u32,
    /// Konten, die nicht gelöscht werden konnten.
    pub failed: u32,
}

/// Eintrag im Wipe-Protokoll mit den Angaben ab #184 (gleiche Datei; ältere
/// Einträge ohne die neuen Felder bleiben lesbar).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WipeEntry {
    #[serde(flatten)]
    pub record: WipeRecord,
    /// Einmal-Kennung der Anweisung; fehlt bei älteren Einträgen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Nicht ausgeführt, weil der Umfang die lokale Grenze überschreitet.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub refused: bool,
    /// Alles erledigt (Konten, Token, Tresor). Fehlt bei älteren Einträgen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub complete: Option<bool>,
}

/// Wurde die Anweisung `id` schon ausgeführt oder abgelehnt (Replay)?
pub fn wipe_seen(path: &std::path::Path, id: &str) -> bool {
    wipe_entries(path)
        .iter()
        .any(|r| r.id.as_deref() == Some(id))
}

/// Lokale Obergrenze für Remote-Wipe (#184), im Tresor gespeichert.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WipeLimit {
    /// Keine Fernlöschung.
    None,
    /// Nur vom Relay bereitgestellte Konten.
    Managed,
    /// Alles einschließlich Tresor (Standard, Entscheidung 2026-12-08).
    All,
}

impl WipeLimit {
    pub fn allows(self, scope: WipeScope) -> bool {
        match self {
            WipeLimit::None => false,
            WipeLimit::Managed => scope == WipeScope::Managed,
            WipeLimit::All => true,
        }
    }
}

const SETTING_WIPE_LIMIT: &str = "relay.wipe_limit";

pub fn wipe_limit(conn: &Connection) -> Result<WipeLimit> {
    let v: Option<String> = conn
        .query_row(
            "SELECT value FROM settings WHERE key = ?1",
            [SETTING_WIPE_LIMIT],
            |r| r.get(0),
        )
        .optional()?;
    Ok(match v.as_deref() {
        Some("none") => WipeLimit::None,
        Some("managed") => WipeLimit::Managed,
        _ => WipeLimit::All,
    })
}

pub fn set_wipe_limit(conn: &Connection, limit: WipeLimit) -> Result<()> {
    let v = match limit {
        WipeLimit::None => "none",
        WipeLimit::Managed => "managed",
        WipeLimit::All => "all",
    };
    conn.execute(
        "INSERT INTO settings(key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        rusqlite::params![SETTING_WIPE_LIMIT, v],
    )?;
    Ok(())
}

/// Höchstzahl der Einträge im Wipe-Protokoll.
pub const WIPE_LOG_MAX: usize = 20;
const WIPE_LOG_BYTES: u64 = 16 * 1024;

/// Liest das Wipe-Protokoll (neueste zuerst). Fehlend oder unlesbar: leer.
pub fn wipe_log(path: &std::path::Path) -> Vec<WipeRecord> {
    wipe_entries(path).into_iter().map(|e| e.record).collect()
}

/// Protokoll mit allen Angaben (neueste zuerst).
pub fn wipe_entries(path: &std::path::Path) -> Vec<WipeEntry> {
    let Ok(meta) = std::fs::metadata(path) else {
        return Vec::new();
    };
    if meta.len() > WIPE_LOG_BYTES {
        return Vec::new();
    }
    std::fs::read(path)
        .ok()
        .and_then(|d| serde_json::from_slice::<Vec<WipeEntry>>(&d).ok())
        .map(|mut v| {
            v.truncate(WIPE_LOG_MAX);
            v
        })
        .unwrap_or_default()
}

pub fn append_wipe_log(path: &std::path::Path, r: WipeRecord) -> std::io::Result<()> {
    append_wipe_entry(
        path,
        WipeEntry {
            record: r,
            id: None,
            refused: false,
            complete: None,
        },
    )
}

/// Neuer Eintrag oben; gibt es schon einen mit derselben Kennung (begonnen
/// → Ergebnis), wird dieser ersetzt.
pub fn append_wipe_entry(path: &std::path::Path, r: WipeEntry) -> std::io::Result<()> {
    let mut v = wipe_entries(path);
    if let Some(id) = &r.id {
        v.retain(|e| e.id.as_ref() != Some(id));
    }
    v.insert(0, r);
    v.truncate(WIPE_LOG_MAX);
    let data = serde_json::to_vec_pretty(&v).map_err(std::io::Error::other)?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, path)
}

// ------------------------------------------------------- Verwaltete Einträge

/// Zuordnung Relay-`id` → lokale Kennung (Mailkonto bzw. DAV-Konto).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Managed {
    #[serde(default)]
    pub accounts: BTreeMap<String, String>,
    #[serde(default)]
    pub dav: BTreeMap<String, String>,
}

impl Managed {
    pub fn has_account(&self, id: &str) -> bool {
        self.accounts.values().any(|v| v == id)
    }
    pub fn has_dav(&self, id: &str) -> bool {
        self.dav.values().any(|v| v == id)
    }
}

pub fn managed(conn: &Connection) -> Result<Managed> {
    let v: Option<String> = conn
        .query_row(
            "SELECT value FROM settings WHERE key = ?1",
            [MANAGED_KEY],
            |r| r.get(0),
        )
        .optional()?;
    // Unlesbar: lieber alles als verwaltet behandeln wäre falsch (nichts
    // bekannt); leer zurückgeben, die Einträge bleiben dann bearbeitbar.
    Ok(v.and_then(|v| serde_json::from_str(&v).ok())
        .unwrap_or_default())
}

pub fn save_managed(conn: &Connection, m: &Managed) -> Result<()> {
    let v =
        serde_json::to_string(m).map_err(|_| Error::InvalidInput("Speichern fehlgeschlagen"))?;
    conn.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2)
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        params![MANAGED_KEY, v],
    )?;
    Ok(())
}

/// Fehler für Änderungen an vom Relay eingerichteten Einträgen.
pub fn ensure_not_managed_account(conn: &Connection, id: &str) -> Result<()> {
    if managed(conn)?.has_account(id) {
        return Err(Error::InvalidInput(
            "Vom Relay eingerichtet: Dieses Konto kann nicht geändert oder gelöscht werden",
        ));
    }
    Ok(())
}

pub fn ensure_not_managed_dav(conn: &Connection, id: &str) -> Result<()> {
    if managed(conn)?.has_dav(id) {
        return Err(Error::InvalidInput(
            "Vom Relay eingerichtet: Dieses Konto kann nicht geändert oder gelöscht werden",
        ));
    }
    Ok(())
}

// ------------------------------------------------------------- Vorschau

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PreviewAccount {
    pub id: String,
    pub name: String,
    pub email: String,
    pub imap: String,
    pub smtp: String,
    /// Aliase (Adressen), schreibgeschützt übernommen (#152).
    pub aliases: Vec<String>,
    /// Schon vom Relay eingerichtet (wird aktualisiert).
    pub exists: bool,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PreviewDav {
    pub id: String,
    pub name: String,
    pub url: String,
    pub exists: bool,
}

/// Was angewendet würde, ohne Passwörter.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    pub accounts: Vec<PreviewAccount>,
    pub dav: Vec<PreviewDav>,
    /// Bisher vom Relay eingerichtet, aber nicht mehr enthalten (werden
    /// wieder normal bearbeitbar, nichts wird gelöscht).
    pub released: usize,
}

pub fn preview(cfg: &ClientConfig, m: &Managed) -> Preview {
    let srv = |s: &Server| format!("{}:{}", s.host, s.port);
    let released = m
        .accounts
        .keys()
        .filter(|k| !cfg.accounts.iter().any(|a| &a.id == *k))
        .count()
        + m.dav
            .keys()
            .filter(|k| !cfg.dav.iter().any(|d| &d.id == *k))
            .count();
    Preview {
        accounts: cfg
            .accounts
            .iter()
            .map(|a| PreviewAccount {
                id: a.id.clone(),
                name: a.account.name.clone(),
                email: a.account.email.clone(),
                imap: srv(&a.account.imap),
                smtp: srv(&a.account.smtp),
                aliases: a.aliases.iter().map(|(e, _)| e.clone()).collect(),
                exists: m.accounts.contains_key(&a.id),
            })
            .collect(),
        dav: cfg
            .dav
            .iter()
            .map(|d| PreviewDav {
                id: d.id.clone(),
                name: d.name.clone(),
                url: d.url.to_string(),
                exists: m.dav.contains_key(&d.id),
            })
            .collect(),
        released,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn json(extra: &str) -> String {
        format!(
            r#"{{"version":1,{extra}"accounts":[{{"id":"a-mail","name":"Alice","email":"alice@example.org","username":"alice","password":"pw-1",
 "imap":{{"host":"imap.example.org","port":993,"security":"tls"}},"smtp":{{"host":"smtp.example.org","port":587,"security":"starttls"}}}}],
 "dav":[{{"id":"a-dav","name":"Kalender","url":"https://dav.example.org/","username":"alice","password":"pw-2"}}]}}"#
        )
    }

    #[test]
    fn gueltig_und_vorschau_ohne_passwort() {
        let c = parse(json("").as_bytes()).unwrap();
        assert_eq!(c.accounts.len(), 1);
        assert_eq!(c.accounts[0].account.smtp.security, Security::StartTls);
        assert_eq!(c.dav[0].url.as_str(), "https://dav.example.org/");
        let mut m = Managed::default();
        m.dav.insert("a-dav".into(), "d1".into());
        m.accounts.insert("alt".into(), "x".into());
        let p = preview(&c, &m);
        assert!(!p.accounts[0].exists && p.dav[0].exists);
        assert_eq!(p.released, 1);
        let s = serde_json::to_string(&p).unwrap();
        assert!(!s.contains("pw-1") && !s.contains("pw-2"));
        assert!(!format!("{c:?}").contains("pw-"));
    }

    #[test]
    fn ungueltig() {
        let base = json("");
        for (alt, neu) in [
            (r#""version":1"#, r#""version":2"#),
            (r#""version":1,"#, r#""version":1,"x":1,"#),
            ("a-dav", "a-mail"),
            ("a-mail", "A Mail"),
            ("\"tls\"", "\"none\""),
            ("https://dav.example.org/", "http://dav.example.org/"),
            ("alice@example.org", "alice"),
            ("\"pw-1\"", "\"\""),
            ("imap.example.org", "imap example.org"),
        ] {
            let data = base.replacen(alt, neu, 1);
            assert!(parse(data.as_bytes()).is_err(), "{alt} -> {neu}");
        }
        assert!(parse(br#"{"version":1}"#).is_err());
        assert!(parse(b"kein json").is_err());
    }
}
