//! Regeln: mehrere Bedingungen (alle/eine), mehrere Aktionen.
//!
//! - Konto (#143): Bedingung `account` grenzt die Regel auf Konten ein
//!   (mehrere = eines davon), unabhängig von „alle/eine“. Ohne sie gilt die
//!   Regel für alle Konten. Alte Regeln mit `accountId` werden beim Lesen
//!   und Speichern zur Konto-Bedingung. „In Ordner verschieben“ verlangt
//!   genau das Konto des Zielordners als Bedingung.
//!
//! - Bedingungen: Absender, Empfänger, Betreff, Text (enthält, ohne
//!   Groß-/Kleinschreibung), Ordner, Label, gelesen/ungelesen. Der Text
//!   verschlüsselter Nachrichten wird nicht geprüft (passt nie).
//! - Aktionen: als gelesen markieren, Label setzen, als Spam (Schlüssel-
//!   wort `$Junk`, dann in den Spam-Ordner), in Ordner verschieben. Erst
//!   Markierungen, dann höchstens eine Verschiebung je Nachricht (erste
//!   zutreffende Regel). Alles über die geprüften Wege (`actions`, `labels`)
//!   – auf dem Server zuerst, lokal danach.
//! - Ausführung: nach dem Abgleich für neue Nachrichten im Posteingang (nicht
//!   beim ersten Abgleich eines Kontos) und auf Wunsch für einen Ordner.
//! - Regeln und Protokoll liegen verschlüsselt im Tresor (`settings`). Das
//!   Protokoll nennt Regel, Anzahl und Fehler, keine Betreffe oder Absender.

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::imap::ImapSession;
use crate::store::Db;
use crate::{actions, labels, remove};

const RULES: &str = "rules";
const LOG: &str = "rules_log";
pub const MAX_RULES: usize = 100;
pub const MAX_CONDITIONS: usize = 10;
pub const MAX_ACTIONS: usize = 5;
pub const MAX_LOG: usize = 200;
/// Höchstzahl Nachrichten je Lauf (manuell).
pub const MAX_BATCH: u32 = 2000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Field {
    From,
    To,
    Subject,
    Text,
    Folder,
    Label,
    Unread,
    Read,
    /// Spam-Score aus einer Kopfzeile (Feature 37); `value`:
    /// `<Kopfzeile>|<ge|le|eq>|<Zahl>`.
    #[serde(rename = "spamScore")]
    SpamScore,
    /// Virus erkannt laut Kopfzeile (Feature 37); `value`: Kopfzeile.
    Virus,
    /// Konto ist … (#143); `value`: Konto-ID. Wirkt als Filter.
    Account,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Condition {
    pub field: Field,
    /// Suchtext; bei `folder` die Ordner-ID, bei `label` das Schlüsselwort,
    /// bei `unread`/`read` leer.
    #[serde(default)]
    pub value: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind",
    deny_unknown_fields
)]
pub enum Action {
    MarkRead,
    Label { keyword: String },
    Spam,
    Move { folder_id: i64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Match {
    All,
    Any,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Rule {
    #[serde(default)]
    pub id: String,
    pub name: String,
    pub enabled: bool,
    /// Nur noch für alte Regeln (vor #143): wird zur Konto-Bedingung.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub account_id: String,
    #[serde(rename = "match")]
    pub matching: Match,
    pub conditions: Vec<Condition>,
    pub actions: Vec<Action>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogEntry {
    pub at: i64,
    pub rule: String,
    pub account_id: String,
    /// `new` (nach dem Abgleich) oder `manual`.
    pub trigger: String,
    pub messages: usize,
    pub error: Option<String>,
}

fn invalid(m: &'static str) -> Error {
    Error::InvalidInput(m)
}

fn get_json<T: for<'de> Deserialize<'de> + Default>(conn: &Connection, key: &str) -> Result<T> {
    let v: Option<String> = conn
        .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
            r.get(0)
        })
        .optional()?;
    Ok(v.and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default())
}

fn put_json<T: Serialize>(conn: &Connection, key: &str, v: &T) -> Result<()> {
    let json = serde_json::to_string(v).map_err(|_| Error::Protocol)?;
    conn.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2)
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        params![key, json],
    )?;
    Ok(())
}

impl Rule {
    /// Konten aus den Konto-Bedingungen (und dem alten Feld); leer = alle.
    pub fn accounts(&self) -> Vec<&str> {
        let mut v: Vec<&str> = self
            .conditions
            .iter()
            .filter(|c| c.field == Field::Account)
            .map(|c| c.value.as_str())
            .collect();
        if !self.account_id.is_empty() && !v.contains(&self.account_id.as_str()) {
            v.push(&self.account_id);
        }
        v
    }

    /// Gilt die Regel für dieses Konto?
    pub fn applies_to(&self, account: &str) -> bool {
        let a = self.accounts();
        a.is_empty() || a.contains(&account)
    }

    /// Altes Feld `accountId` in eine Konto-Bedingung (vorn) überführen.
    fn normalize(&mut self) {
        if self.account_id.is_empty() {
            return;
        }
        let id = std::mem::take(&mut self.account_id);
        if !self
            .conditions
            .iter()
            .any(|c| c.field == Field::Account && c.value == id)
        {
            self.conditions.insert(
                0,
                Condition {
                    field: Field::Account,
                    value: id,
                },
            );
        }
    }
}

pub fn list(conn: &Connection) -> Result<Vec<Rule>> {
    let mut v: Vec<Rule> = get_json(conn, RULES)?;
    v.iter_mut().for_each(Rule::normalize);
    Ok(v)
}

pub fn log(conn: &Connection) -> Result<Vec<LogEntry>> {
    get_json(conn, LOG)
}

/// Konto eines wählbaren Ordners.
fn folder_account(conn: &Connection, id: i64) -> Result<String> {
    conn.query_row(
        "SELECT account_id FROM folders WHERE id = ?1 AND selectable = 1",
        [id],
        |r| r.get(0),
    )
    .optional()?
    .ok_or(invalid("Ordner der Regel gibt es nicht"))
}

fn folder_of(conn: &Connection, account: &str, id: i64) -> Result<(String, Option<String>)> {
    conn.query_row(
        "SELECT name, special_use FROM folders WHERE id = ?1 AND account_id = ?2 AND selectable = 1",
        params![id, account],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()?
    .ok_or(invalid("Ordner der Regel gehört nicht zum Konto"))
}

/// Prüft eine Regel (Nutzereingabe) gegen Konto, Ordner und Grenzen.
pub fn validate(conn: &Connection, r: &Rule) -> Result<()> {
    let name = r.name.trim();
    if name.is_empty() || name.chars().count() > 100 || name.chars().any(char::is_control) {
        return Err(invalid("Regelname fehlt oder ist zu lang"));
    }
    let mut r = r.clone();
    r.normalize();
    let scope: Vec<String> = r.accounts().iter().map(|s| (*s).to_owned()).collect();
    for (i, a) in scope.iter().enumerate() {
        crate::account::get(conn, a)?;
        if scope[..i].contains(a) {
            return Err(invalid("Ein Konto steht doppelt in den Bedingungen"));
        }
    }
    let others = r
        .conditions
        .iter()
        .filter(|c| c.field != Field::Account)
        .count();
    if others == 0 || others > MAX_CONDITIONS || scope.len() > MAX_CONDITIONS {
        return Err(invalid(
            "1 bis 10 Bedingungen außer „Konto“ (Konto allein wäre jede Nachricht)",
        ));
    }
    if r.actions.is_empty() || r.actions.len() > MAX_ACTIONS {
        return Err(invalid("1 bis 5 Aktionen"));
    }
    for c in &r.conditions {
        match c.field {
            Field::From | Field::To | Field::Subject | Field::Text => {
                let v = c.value.trim();
                if v.is_empty() || v.chars().count() > 200 || v.chars().any(char::is_control) {
                    return Err(invalid("Suchtext fehlt oder ist zu lang"));
                }
            }
            Field::Folder => {
                let id: i64 = c.value.parse().map_err(|_| invalid("Ordner fehlt"))?;
                let acc = folder_account(conn, id)?;
                if !scope.is_empty() && !scope.contains(&acc) {
                    return Err(invalid(
                        "Der Ordner der Bedingung gehört zu keinem Konto der Regel",
                    ));
                }
            }
            Field::Account => {}
            Field::Label => {
                if !labels::valid_keyword(&c.value) || c.value.starts_with('$') {
                    return Err(invalid("Ungültiges Label in der Bedingung"));
                }
            }
            Field::Unread | Field::Read => {}
            Field::SpamScore => {
                score_condition(&c.value)
                    .ok_or(invalid("Spam-Score: Kopfzeile, Vergleich und Zahl angeben"))?;
            }
            Field::Virus => {
                if !valid_header_name(&c.value) {
                    return Err(invalid("Kopfzeile für „Virus erkannt“ ist ungültig"));
                }
            }
        }
    }
    let mut moves = 0;
    for a in &r.actions {
        match a {
            Action::MarkRead => {}
            Action::Label { keyword } => {
                if !labels::valid_keyword(keyword) || keyword.starts_with('$') {
                    return Err(invalid("Ungültiges Label in der Aktion"));
                }
            }
            Action::Spam => {
                moves += 1;
                // Mit Konto-Bedingung muss jedes Konto einen Spam-Ordner
                // haben; ohne sie wird in Konten ohne Spam-Ordner nur
                // markiert ($Junk).
                for a in &scope {
                    junk_folder(conn, a)?
                        .ok_or(invalid("Ein Konto der Regel hat keinen Spam-Ordner"))?;
                }
            }
            Action::Move { folder_id } => {
                moves += 1;
                let acc = folder_account(conn, *folder_id)?;
                if scope.len() != 1 || scope[0] != acc {
                    return Err(invalid(
                        "Verschieben in einen Ordner braucht die Bedingung „Konto ist“ mit genau dem Konto des Zielordners",
                    ));
                }
            }
        }
    }
    if moves > 1 {
        return Err(invalid(
            "Höchstens eine Verschiebung (Ordner oder Spam) je Regel",
        ));
    }
    Ok(())
}

fn junk_folder(conn: &Connection, account: &str) -> Result<Option<i64>> {
    Ok(conn
        .query_row(
            "SELECT id FROM folders WHERE account_id = ?1 AND special_use = 'junk' AND selectable = 1
             ORDER BY id LIMIT 1",
            [account],
            |r| r.get(0),
        )
        .optional()?)
}

/// Speichert eine Regel (neu oder ersetzt nach `id`). Gibt sie zurück.
pub fn save(conn: &Connection, mut r: Rule) -> Result<Rule> {
    validate(conn, &r)?;
    r.normalize();
    r.name = r.name.trim().to_owned();
    for c in &mut r.conditions {
        c.value = c.value.trim().to_owned();
    }
    let mut all = list(conn)?;
    if r.id.is_empty() {
        if all.len() >= MAX_RULES {
            return Err(invalid("Zu viele Regeln (höchstens 100)"));
        }
        r.id = crate::account::new_id();
        all.push(r.clone());
    } else {
        let slot = all
            .iter_mut()
            .find(|x| x.id == r.id)
            .ok_or(Error::NotFound)?;
        *slot = r.clone();
    }
    put_json(conn, RULES, &all)?;
    Ok(r)
}

pub fn delete(conn: &Connection, id: &str) -> Result<()> {
    let mut all = list(conn)?;
    let n = all.len();
    all.retain(|r| r.id != id);
    if all.len() == n {
        return Err(Error::NotFound);
    }
    put_json(conn, RULES, &all)
}

/// Verschiebt eine Regel in der Reihenfolge (`up`: früher prüfen).
pub fn reorder(conn: &Connection, id: &str, up: bool) -> Result<()> {
    let mut all = list(conn)?;
    let i = all.iter().position(|r| r.id == id).ok_or(Error::NotFound)?;
    let j = if up {
        i.checked_sub(1)
    } else {
        (i + 1 < all.len()).then_some(i + 1)
    };
    if let Some(j) = j {
        all.swap(i, j);
        put_json(conn, RULES, &all)?;
    }
    Ok(())
}

fn append_log(conn: &Connection, e: LogEntry) -> Result<()> {
    let mut l = log(conn)?;
    l.insert(0, e);
    l.truncate(MAX_LOG);
    put_json(conn, LOG, &l)
}

/// Daten einer Nachricht für die Prüfung.
#[derive(Clone, Debug, Default)]
pub struct Candidate {
    pub id: i64,
    pub folder_id: i64,
    pub from: String,
    pub to: String,
    pub subject: String,
    pub flags: String,
    pub encrypted: bool,
    /// Nur geladen, wenn eine Regel den Text prüft.
    pub text: Option<String>,
}

fn contains(hay: &str, needle: &str) -> bool {
    hay.to_lowercase().contains(&needle.to_lowercase())
}

/// Größter ausgewerteter Nachrichtenkopf.
const MAX_HEADER_BLOCK: usize = 64 * 1024;

/// Name einer Kopfzeile (Buchstaben, Ziffern, `-`, 1–64 Zeichen).
pub fn valid_header_name(n: &str) -> bool {
    !n.is_empty() && n.len() <= 64 && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// Vergleich für den Spam-Score.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cmp {
    Ge,
    Le,
    Eq,
}

/// `<Kopfzeile>|<ge|le|eq>|<Zahl>` aus einer Bedingung.
pub fn score_condition(v: &str) -> Option<(String, Cmp, f64)> {
    let mut p = v.split('|');
    let (name, op, num) = (p.next()?.trim(), p.next()?.trim(), p.next()?.trim());
    if p.next().is_some() || !valid_header_name(name) || num.len() > 12 {
        return None;
    }
    let op = match op {
        "ge" => Cmp::Ge,
        "le" => Cmp::Le,
        "eq" => Cmp::Eq,
        _ => return None,
    };
    let n: f64 = num
        .parse()
        .ok()
        .filter(|n: &f64| n.is_finite() && n.abs() <= 1000.0)?;
    Some((name.to_owned(), op, n))
}

/// Kopf einer Rohnachricht (bis zur ersten Leerzeile, begrenzt).
fn header_block(raw: &[u8]) -> String {
    let raw = &raw[..raw.len().min(MAX_HEADER_BLOCK)];
    let end = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .or_else(|| raw.windows(2).position(|w| w == b"\n\n"))
        .unwrap_or(raw.len());
    String::from_utf8_lossy(&raw[..end]).into_owned()
}

/// Wert des ersten Vorkommens einer Kopfzeile (gefaltete Zeilen entfaltet).
/// Das erste Vorkommen setzt der annehmende Server; weiter unten stehende
/// (etwa vom Absender gefälschte) zählen nicht.
pub fn first_header(block: &str, name: &str) -> Option<String> {
    let mut lines = block.lines().peekable();
    while let Some(line) = lines.next() {
        let Some((n, v)) = line.split_once(':') else {
            continue;
        };
        if line.starts_with([' ', '\t']) || !n.trim().eq_ignore_ascii_case(name) {
            continue;
        }
        let mut value = v.trim().to_owned();
        while let Some(next) = lines.peek().filter(|l| l.starts_with([' ', '\t'])) {
            value.push(' ');
            value.push_str(next.trim());
            lines.next();
        }
        return Some(
            value
                .chars()
                .filter(|c| !c.is_control())
                .take(1000)
                .collect(),
        );
    }
    None
}

/// Spam-Score aus dem Wert einer Kopfzeile: Zahl (`X-Spam-Score: 5.2`),
/// `score=`/`hits=` (`X-Spam-Status: Yes, score=7.3 required=5.0`) oder
/// Sterne (`X-Spam-Level: *****`).
pub fn spam_score(value: &str) -> Option<f64> {
    let v = value.trim();
    if let Ok(n) = v.parse::<f64>() {
        return n.is_finite().then_some(n);
    }
    if !v.is_empty() && v.len() <= 100 && v.bytes().all(|b| b == b'*') {
        return Some(v.len() as f64);
    }
    v.split(|c: char| c.is_whitespace() || c == ',' || c == ';')
        .find_map(|t| {
            let lower = t.to_ascii_lowercase();
            let num = lower
                .strip_prefix("score=")
                .or_else(|| lower.strip_prefix("hits="))?;
            num.parse::<f64>().ok().filter(|n| n.is_finite())
        })
}

/// Virus erkannt laut Wert einer Kopfzeile (`Yes …`, `Infected`, `… found`).
pub fn virus_found(value: &str) -> bool {
    let v = value.trim().to_ascii_lowercase();
    v.starts_with("yes") || v.contains("infected") || v.contains("found")
}

fn header_test(c: &Condition, headers: Option<&str>) -> bool {
    let Some(block) = headers else {
        return false;
    };
    match c.field {
        Field::SpamScore => {
            let Some((name, op, n)) = score_condition(&c.value) else {
                return false;
            };
            first_header(block, &name)
                .and_then(|v| spam_score(&v))
                .is_some_and(|s| match op {
                    Cmp::Ge => s >= n,
                    Cmp::Le => s <= n,
                    Cmp::Eq => (s - n).abs() < 1e-9,
                })
        }
        Field::Virus => {
            valid_header_name(&c.value)
                && first_header(block, &c.value).is_some_and(|v| virus_found(&v))
        }
        _ => false,
    }
}

/// Passt die Regel auf die Nachricht?
pub fn matches(r: &Rule, m: &Candidate) -> bool {
    matches_with(r, m, None)
}

/// Wie [`matches`], mit dem Kopf der Nachricht für Kopfzeilen-Bedingungen.
pub fn matches_with(r: &Rule, m: &Candidate, headers: Option<&str>) -> bool {
    let test = |c: &Condition| match c.field {
        Field::From => contains(&m.from, &c.value),
        Field::To => contains(&m.to, &c.value),
        Field::Subject => contains(&m.subject, &c.value),
        Field::Text => !m.encrypted && m.text.as_deref().is_some_and(|t| contains(t, &c.value)),
        Field::Folder => c.value.parse::<i64>().is_ok_and(|f| f == m.folder_id),
        Field::Label => m
            .flags
            .split_whitespace()
            .any(|f| f.eq_ignore_ascii_case(&c.value)),
        Field::Unread => !m.flags.split_whitespace().any(|f| f == "\\Seen"),
        Field::Read => m.flags.split_whitespace().any(|f| f == "\\Seen"),
        Field::SpamScore | Field::Virus => header_test(c, headers),
        // Konto wirkt als Filter (`applies_to`), nicht hier.
        Field::Account => true,
    };
    let mut conds = r.conditions.iter().filter(|c| c.field != Field::Account);
    match r.matching {
        Match::All => conds.all(test),
        Match::Any => conds.any(test),
    }
}

fn candidates(
    conn: &Connection,
    account: &str,
    where_sql: &str,
    arg: i64,
    (need_text, need_headers): (bool, bool),
) -> Result<Vec<(Candidate, Option<String>)>> {
    let mut st = conn.prepare(&format!(
        "SELECT id, folder_id, from_addr, to_addrs, subject, flags, encrypted, raw
         FROM messages WHERE account_id = ?1 AND {where_sql} ORDER BY id LIMIT ?3"
    ))?;
    let rows = st.query_map(params![account, arg, MAX_BATCH], |r| {
        let raw: Option<Vec<u8>> = if need_text || need_headers {
            r.get(7)?
        } else {
            None
        };
        Ok((
            Candidate {
                id: r.get(0)?,
                folder_id: r.get(1)?,
                from: r.get(2)?,
                to: r.get(3)?,
                subject: r.get(4)?,
                flags: r.get(5)?,
                encrypted: r.get(6)?,
                text: None,
            },
            raw,
        ))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (mut c, raw) = row?;
        let raw = raw.map(zeroize::Zeroizing::new);
        if need_text
            && let Some(raw) = &raw
            && !c.encrypted
        {
            c.text = crate::mime::summarize(raw).ok().map(|s| s.search_text);
        }
        // Kopfzeilen auch bei verschlüsselten Nachrichten: der äußere Kopf
        // stammt vom Server (Spam-/Virenprüfung), nicht aus dem Inhalt.
        let headers = raw
            .as_deref()
            .filter(|_| need_headers)
            .map(|r| header_block(r));
        out.push((c, headers));
    }
    Ok(out)
}

/// Treffer einer Regel: Name, (Ordner, Nachricht) und Aktionen.
#[derive(Debug)]
struct Hit {
    rule: String,
    ids: Vec<(i64, i64)>,
    actions: Vec<Action>,
}

/// Geplante Änderungen in Regelreihenfolge.
#[derive(Debug, Default)]
struct Work {
    hits: Vec<Hit>,
}

fn plan(conn: &Connection, account: &str, cands: &[(Candidate, Option<String>)]) -> Result<Work> {
    let rules: Vec<Rule> = list(conn)?
        .into_iter()
        .filter(|r| r.enabled && r.applies_to(account))
        .collect();
    let mut moved: Vec<i64> = Vec::new();
    let mut work = Work::default();
    for r in &rules {
        let ids: Vec<(i64, i64)> = cands
            .iter()
            .filter(|(m, h)| !moved.contains(&m.id) && matches_with(r, m, h.as_deref()))
            .map(|(m, _)| (m.folder_id, m.id))
            .collect();
        if ids.is_empty() {
            continue;
        }
        if r.actions
            .iter()
            .any(|a| matches!(a, Action::Move { .. } | Action::Spam))
        {
            moved.extend(ids.iter().map(|(_, id)| *id));
        }
        work.hits.push(Hit {
            rule: r.name.clone(),
            ids,
            actions: r.actions.clone(),
        });
    }
    Ok(work)
}

/// Ergebnis eines Laufs.
#[derive(Clone, Debug, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RunReport {
    pub rules: usize,
    pub messages: usize,
    pub errors: usize,
}

async fn apply<D: Db>(
    db: &D,
    session: &mut ImapSession,
    account: &str,
    work: Work,
    trigger: &str,
) -> Result<RunReport> {
    let mut rep = RunReport::default();
    for Hit {
        rule,
        ids,
        actions: acts,
    } in work.hits
    {
        let mut by_folder: Vec<(i64, Vec<i64>)> = Vec::new();
        for (f, id) in ids {
            match by_folder.iter_mut().find(|(x, _)| *x == f) {
                Some((_, v)) => v.push(id),
                None => by_folder.push((f, vec![id])),
            }
        }
        let mut count = 0;
        let mut error = None;
        for (folder, ids) in by_folder {
            let r = async {
                // Erst Markierungen, dann Verschieben.
                for a in &acts {
                    match a {
                        Action::MarkRead => {
                            actions::set_flag(
                                db,
                                session,
                                account,
                                folder,
                                &ids,
                                actions::Flag::Seen,
                                true,
                            )
                            .await?;
                        }
                        Action::Label { keyword } => {
                            labels::set(db, session, account, folder, &ids, keyword, true).await?;
                        }
                        Action::Spam => {
                            // Schlüsselwort ist Zusatz; lehnt der Server es ab,
                            // wird trotzdem verschoben.
                            let _ = set_junk(db, session, account, folder, &ids).await;
                        }
                        Action::Move { .. } => {}
                    }
                }
                let target = acts.iter().find_map(|a| match a {
                    Action::Move { folder_id } => Some(Ok(*folder_id)),
                    // Ohne Spam-Ordner (Regel für alle Konten): nur markiert.
                    Action::Spam => db.run(|c| junk_folder(c, account)).transpose(),
                    _ => None,
                });
                if let Some(t) = target {
                    let t = t?;
                    // Zielordner eines anderen Kontos: nie verschieben.
                    if db.run(|c| folder_of(c, account, t)).is_err() {
                        return Err(invalid("Zielordner gehört nicht zu diesem Konto"));
                    }
                    if t != folder {
                        let p = db.run(|c| actions::move_plan(c, account, folder, &ids, t))?;
                        actions::execute_move(db, session, account, &p).await?;
                    }
                }
                Ok::<usize, Error>(ids.len())
            }
            .await;
            match r {
                Ok(n) => count += n,
                Err(e) => {
                    rep.errors += 1;
                    error = Some(e.to_string());
                }
            }
        }
        rep.rules += 1;
        rep.messages += count;
        db.run(|c| {
            append_log(
                c,
                LogEntry {
                    at: now(),
                    rule: rule.clone(),
                    account_id: account.to_owned(),
                    trigger: trigger.to_owned(),
                    messages: count,
                    error: error.clone(),
                },
            )
        })?;
    }
    Ok(rep)
}

async fn set_junk<D: Db>(
    db: &D,
    session: &mut ImapSession,
    account: &str,
    folder: i64,
    ids: &[i64],
) -> Result<()> {
    let p = db.run(|c| remove::plan(c, account, folder, ids, true))?;
    let set = p
        .uids
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(",");
    session
        .select(&p.folder)
        .await
        .map_err(crate::sync::imap_err)?;
    use futures::TryStreamExt;
    let _: Vec<_> = session
        .uid_store(&set, "+FLAGS.SILENT ($Junk)")
        .await
        .map_err(crate::sync::imap_err)?
        .try_collect()
        .await
        .map_err(crate::sync::imap_err)?;
    Ok(())
}

/// Brauchen aktive Regeln des Kontos den Text bzw. den Kopf der Nachricht?
fn needs(conn: &Connection, account: &str) -> Result<(bool, bool)> {
    let rules = list(conn)?;
    let any = |f: &dyn Fn(Field) -> bool| {
        rules
            .iter()
            .any(|r| r.enabled && r.applies_to(account) && r.conditions.iter().any(|c| f(c.field)))
    };
    Ok((
        any(&|f| f == Field::Text),
        any(&|f| matches!(f, Field::SpamScore | Field::Virus)),
    ))
}

fn has_rules(conn: &Connection, account: &str) -> Result<bool> {
    Ok(list(conn)?
        .iter()
        .any(|r| r.enabled && r.applies_to(account)))
}

/// Nach dem Abgleich: Regeln für neue Nachrichten im Posteingang (ID größer
/// als `after`, vor dem Abgleich ermittelt).
pub async fn run_new<D: Db>(
    db: &D,
    session: &mut ImapSession,
    account: &str,
    after: i64,
) -> Result<RunReport> {
    if !db.run(|c| has_rules(c, account))? {
        return Ok(RunReport::default());
    }
    let work = db.run(|c| {
        let text = needs(c, account)?;
        let cands = candidates(
            c,
            account,
            "id > ?2 AND folder_id IN (SELECT id FROM folders WHERE account_id = ?1
                AND (special_use = 'inbox' OR upper(name) = 'INBOX'))",
            after,
            text,
        )?;
        plan(c, account, &cands)
    })?;
    apply(db, session, account, work, "new").await
}

/// Auf Wunsch: Regeln auf einen Ordner anwenden (höchstens [`MAX_BATCH`]).
pub async fn run_folder<D: Db>(
    db: &D,
    session: &mut ImapSession,
    account: &str,
    folder_id: i64,
) -> Result<RunReport> {
    let work = db.run(|c| {
        folder_of(c, account, folder_id)?;
        let text = needs(c, account)?;
        let cands = candidates(c, account, "folder_id = ?2", folder_id, text)?;
        plan(c, account, &cands)
    })?;
    apply(db, session, account, work, "manual").await
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(m: Match, conds: Vec<Condition>) -> Rule {
        Rule {
            id: "r".into(),
            name: "R".into(),
            enabled: true,
            account_id: "a".into(),
            matching: m,
            conditions: conds,
            actions: vec![Action::MarkRead],
        }
    }

    fn c(field: Field, value: &str) -> Condition {
        Condition {
            field,
            value: value.into(),
        }
    }

    #[test]
    fn bedingungen() {
        let m = Candidate {
            id: 1,
            folder_id: 3,
            from: "Bob <bob@Example.org>".into(),
            to: "alice@example.org".into(),
            subject: "Rechnung Dezember".into(),
            flags: "Wichtig".into(),
            encrypted: false,
            text: Some("Bitte bis Freitag zahlen".into()),
        };
        assert!(matches(
            &rule(
                Match::All,
                vec![c(Field::From, "bob@example"), c(Field::Subject, "rechnung")]
            ),
            &m
        ));
        assert!(!matches(
            &rule(
                Match::All,
                vec![c(Field::From, "bob"), c(Field::Subject, "Angebot")]
            ),
            &m
        ));
        assert!(matches(
            &rule(
                Match::Any,
                vec![c(Field::From, "carol"), c(Field::Text, "FREITAG")]
            ),
            &m
        ));
        assert!(matches(
            &rule(
                Match::All,
                vec![
                    c(Field::Folder, "3"),
                    c(Field::Label, "wichtig"),
                    c(Field::Unread, "")
                ]
            ),
            &m
        ));
        assert!(!matches(&rule(Match::All, vec![c(Field::Read, "")]), &m));
        let enc = Candidate {
            encrypted: true,
            ..m.clone()
        };
        assert!(!matches(
            &rule(Match::All, vec![c(Field::Text, "Freitag")]),
            &enc
        ));
    }

    #[test]
    fn format_unbekannte_felder() {
        assert!(serde_json::from_str::<Rule>(
            r#"{"name":"x","enabled":true,"accountId":"a","match":"all","conditions":[],"actions":[],"x":1}"#
        )
        .is_err());
        let a: Action = serde_json::from_str(r#"{"kind":"move","folderId":4}"#).unwrap();
        assert_eq!(a, Action::Move { folder_id: 4 });
    }
}
