//! iCalendar (RFC 5545) und vCard (RFC 2426/6350): Inhaltszeilen lesen und
//! schreiben, Termine und Kontakte auslesen und gezielt ändern.
//!
//! Vertrauensgrenze: Die Daten kommen vom DAV-Server. Größe und Zeilenzahl
//! sind begrenzt; unbekannte Eigenschaften bleiben beim Bearbeiten erhalten,
//! werden aber nie ausgewertet. Texte für die Oberfläche werden von
//! Steuer- und Bidi-Zeichen bereinigt.

use jiff::civil::{Date, DateTime, Time, Weekday};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Span, Timestamp};

use crate::error::{Error, Result};

/// Höchstgröße eines Objekts (Termin oder Kontakt).
pub const MAX_OBJECT: usize = 1024 * 1024;
const MAX_LINES: usize = 20_000;
/// Höchstzahl erzeugter Wiederholungen je Abfrage und Termin.
const MAX_OCCURRENCES: usize = 1000;
/// Höchstzahl geprüfter Wiederholungsschritte.
const MAX_STEPS: usize = 50_000;

// ---------------------------------------------------------------------------
// Inhaltszeilen

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    /// Gruppe (vCard, z. B. `item1`), sonst leer.
    pub group: String,
    /// Name in Großbuchstaben.
    pub name: String,
    pub params: Vec<(String, String)>,
    /// Wert wie übertragen (mit Escapes).
    pub value: String,
}

impl Line {
    pub fn new(name: &str, value: &str) -> Line {
        Line {
            group: String::new(),
            name: name.to_owned(),
            params: Vec::new(),
            value: value.to_owned(),
        }
    }

    pub fn param(&self, key: &str) -> Option<&str> {
        self.params
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.as_str())
    }

    fn with_param(mut self, key: &str, value: &str) -> Line {
        self.params.push((key.to_owned(), value.to_owned()));
        self
    }
}

/// Zerlegt ein Objekt in Zeilen (entfaltet, ungültige Zeilen übersprungen).
pub fn parse(text: &str) -> Result<Vec<Line>> {
    parse_limited(text, MAX_OBJECT, MAX_LINES)
}

/// Wie [`parse`], mit eigenen Grenzen (z. B. für abonnierte Kalender).
pub fn parse_limited(text: &str, max_bytes: usize, max_lines: usize) -> Result<Vec<Line>> {
    if text.len() > max_bytes {
        return Err(Error::MessageTooLarge);
    }
    let mut out: Vec<String> = Vec::new();
    for raw in text.split('\n') {
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        if let Some(cont) = raw.strip_prefix([' ', '\t']) {
            if let Some(last) = out.last_mut() {
                last.push_str(cont);
            }
            continue;
        }
        if raw.is_empty() {
            continue;
        }
        if out.len() >= max_lines {
            return Err(Error::Unparsable);
        }
        out.push(raw.to_owned());
    }
    // Steuerzeichen (außer Tab) innerhalb einer Zeile entfernen: Ein
    // einzelnes CR würde beim erneuten Schreiben sonst eine neue Zeile
    // einschleusen können.
    Ok(out
        .iter()
        .map(|l| {
            if l.chars().any(|c| c.is_control() && c != '\t') {
                l.chars()
                    .filter(|c| !c.is_control() || *c == '\t')
                    .collect()
            } else {
                l.clone()
            }
        })
        .filter_map(|l: String| parse_line(&l))
        .collect())
}

fn parse_line(s: &str) -> Option<Line> {
    // Name bis ';' oder ':'.
    let end = s.find([';', ':'])?;
    let full = &s[..end];
    let (group, name) = match full.rsplit_once('.') {
        Some((g, n)) => (g.to_owned(), n),
        None => (String::new(), full),
    };
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return None;
    }
    let mut params = Vec::new();
    let mut rest = &s[end..];
    while let Some(r) = rest.strip_prefix(';') {
        // key=value, value ggf. in Anführungszeichen.
        let eq = r.find('=')?;
        let key = &r[..eq];
        let mut v = &r[eq + 1..];
        let value;
        if let Some(q) = v.strip_prefix('"') {
            let close = q.find('"')?;
            value = q[..close].to_owned();
            v = &q[close + 1..];
            // Mehrere Werte: "a","b" → nur weiterlesen bis ; oder :
            let stop = v.find([';', ':']).unwrap_or(v.len());
            v = &v[stop..];
        } else {
            let stop = v.find([';', ':'])?;
            value = v[..stop].to_owned();
            v = &v[stop..];
        }
        params.push((key.to_ascii_uppercase(), value));
        rest = v;
    }
    let value = rest.strip_prefix(':')?;
    Some(Line {
        group,
        name: name.to_ascii_uppercase(),
        params,
        value: value.to_owned(),
    })
}

/// Schreibt Zeilen mit CRLF und Faltung nach 75 Bytes.
pub fn write(lines: &[Line]) -> String {
    let mut out = String::new();
    for l in lines {
        let mut s = String::new();
        if !l.group.is_empty() {
            s.push_str(&l.group);
            s.push('.');
        }
        s.push_str(&l.name);
        for (k, v) in &l.params {
            s.push(';');
            s.push_str(k);
            s.push('=');
            if v.contains([';', ':', ',']) {
                s.push('"');
                s.push_str(&v.replace('"', ""));
                s.push('"');
            } else {
                s.push_str(v);
            }
        }
        s.push(':');
        s.push_str(&l.value);
        fold_into(&mut out, &s);
    }
    out
}

fn fold_into(out: &mut String, s: &str) {
    let mut width = 0;
    for ch in s.chars() {
        let n = ch.len_utf8();
        if width + n > 75 {
            out.push_str("\r\n ");
            width = 1;
        }
        out.push(ch);
        width += n;
    }
    out.push_str("\r\n");
}

/// Wert einer TEXT-Eigenschaft entschlüsseln und bereinigen.
pub fn unescape(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut it = v.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some('n' | 'N') => out.push('\n'),
                Some(o) => out.push(o),
                None => {}
            }
        } else {
            out.push(c);
        }
    }
    clean_text(&out)
}

/// Text für die Anzeige: keine Steuer- und Bidi-Zeichen außer Zeilenumbruch.
pub fn clean_text(s: &str) -> String {
    s.chars()
        .filter(|&c| c == '\n' || !(c.is_control() || crate::mime::is_bidi_control(c)))
        .collect::<String>()
        .trim()
        .to_owned()
}

/// Wert für eine TEXT-Eigenschaft schreiben.
pub fn escape(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    for c in v.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            ';' => out.push_str("\\;"),
            ',' => out.push_str("\\,"),
            '\n' => out.push_str("\\n"),
            '\r' => {}
            c if c.is_control() || crate::mime::is_bidi_control(c) => {}
            c => out.push(c),
        }
    }
    out
}

/// Strukturierter Wert (N, ORG, ADR): Teile an unmaskierten `;`.
fn components(v: &str) -> Vec<String> {
    let mut parts = vec![String::new()];
    let mut esc = false;
    for c in v.chars() {
        if esc {
            parts.last_mut().unwrap().push('\\');
            parts.last_mut().unwrap().push(c);
            esc = false;
        } else if c == '\\' {
            esc = true;
        } else if c == ';' {
            parts.push(String::new());
        } else {
            parts.last_mut().unwrap().push(c);
        }
    }
    parts.iter().map(|p| unescape(p)).collect()
}

/// Bereich `BEGIN:<comp>` … `END:<comp>` (Indizes der beiden Zeilen).
pub(crate) fn component_ranges(lines: &[Line], comp: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut start = None;
    for (i, l) in lines.iter().enumerate() {
        if l.name == "BEGIN" && l.value.eq_ignore_ascii_case(comp) {
            if depth == 0 {
                start = Some(i);
            }
            depth += 1;
        } else if l.name == "END" && l.value.eq_ignore_ascii_case(comp) && depth > 0 {
            depth -= 1;
            if depth == 0
                && let Some(s) = start.take()
            {
                out.push((s, i));
            }
        }
    }
    out
}

/// Zeilen direkt im Bereich (ohne verschachtelte Komponenten wie VALARM).
pub(crate) fn own_lines(lines: &[Line], (s, e): (usize, usize)) -> Vec<(usize, &Line)> {
    let mut depth = 0;
    let mut out = Vec::new();
    for (i, l) in lines.iter().enumerate().take(e).skip(s + 1) {
        if l.name == "BEGIN" {
            depth += 1;
        } else if l.name == "END" {
            depth -= 1;
        } else if depth == 0 {
            out.push((i, l));
        }
    }
    out
}

pub(crate) fn get<'a>(own: &[(usize, &'a Line)], name: &str) -> Option<&'a Line> {
    own.iter().find(|(_, l)| l.name == name).map(|(_, l)| *l)
}

// ---------------------------------------------------------------------------
// Zeitangaben

/// Zeitpunkt eines Termins.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum When {
    /// Ganztägig.
    Date(Date),
    /// UTC.
    Utc(Timestamp),
    /// Mit Zeitzone (IANA).
    Zoned(DateTime, TimeZone),
    /// Ohne Zeitzone: Ortszeit des Betrachters.
    Floating(DateTime),
}

fn parse_date(v: &str) -> Option<Date> {
    Date::strptime("%Y%m%d", v).ok()
}

fn parse_datetime(v: &str) -> Option<DateTime> {
    DateTime::strptime("%Y%m%dT%H%M%S", v).ok()
}

fn add_days(d: Date, n: i64) -> Option<Date> {
    d.checked_add(Span::new().try_days(n).ok()?).ok()
}

impl When {
    fn parse(l: &Line) -> Option<When> {
        let v = l.value.trim();
        if l.param("VALUE")
            .is_some_and(|x| x.eq_ignore_ascii_case("DATE"))
            || v.len() == 8
        {
            return parse_date(v).map(When::Date);
        }
        if let Some(u) = v.strip_suffix('Z') {
            let dt = parse_datetime(u)?;
            return TimeZone::UTC.to_timestamp(dt).ok().map(When::Utc);
        }
        let dt = parse_datetime(v)?;
        match l.param("TZID").map(tz_from_id) {
            Some(Some(tz)) => Some(When::Zoned(dt, tz)),
            // Unbekannte Zeitzone: wie Ortszeit behandeln.
            _ => Some(When::Floating(dt)),
        }
    }

    fn civil(&self) -> DateTime {
        match self {
            When::Date(d) => d.to_datetime(Time::midnight()),
            When::Utc(u) => TimeZone::UTC.to_datetime(*u),
            When::Zoned(n, _) | When::Floating(n) => *n,
        }
    }

    fn with_civil(&self, n: DateTime) -> When {
        match self {
            When::Date(_) => When::Date(n.date()),
            When::Utc(_) => TimeZone::UTC
                .to_timestamp(n)
                .map(When::Utc)
                .unwrap_or_else(|_| self.clone()),
            When::Zoned(_, tz) => When::Zoned(n, tz.clone()),
            When::Floating(_) => When::Floating(n),
        }
    }

    /// Sekunden seit 1970 (UTC); Datum und Ortszeit nach `local`. Lücken
    /// und Doppelungen bei der Zeitumstellung wie RFC 5545 (`compatible`).
    pub fn epoch(&self, local: &TimeZone) -> i64 {
        let resolve = |tz: &TimeZone, n: DateTime| {
            tz.to_ambiguous_timestamp(n)
                .compatible()
                .or_else(|_| TimeZone::UTC.to_timestamp(n))
                .map(|t| t.as_second())
                .unwrap_or(0)
        };
        match self {
            When::Utc(u) => u.as_second(),
            When::Zoned(n, tz) => resolve(tz, *n),
            When::Date(_) | When::Floating(_) => resolve(local, self.civil()),
        }
    }
}

/// Zeitzone des Systems (für Hintergrundaufgaben ohne Oberfläche).
pub fn system_zone() -> TimeZone {
    TimeZone::system()
}

/// Ortszeitzone des Betrachters (IANA-Name aus der Oberfläche); UTC, wenn unbekannt.
pub fn local_zone(id: &str) -> TimeZone {
    let id = id.trim();
    if id.is_empty() || id.len() > 100 {
        return TimeZone::UTC;
    }
    TimeZone::get(id).unwrap_or(TimeZone::UTC)
}

/// Zeitzone aus einer TZID; auch Präfixe wie `/mozilla.org/…/Europe/Berlin`.
pub fn tz_from_id(id: &str) -> Option<TimeZone> {
    let id = id.trim().trim_matches('"');
    if id.is_empty() || id.len() > 200 {
        return None;
    }
    match id {
        "UTC" | "GMT" | "Z" | "Etc/UTC" => return Some(TimeZone::UTC),
        "W. Europe Standard Time" | "Romance Standard Time" | "Central Europe Standard Time" => {
            return TimeZone::get("Europe/Berlin").ok();
        }
        _ => {}
    }
    if let Ok(tz) = TimeZone::get(id) {
        return Some(tz);
    }
    // Letzte zwei Pfadteile (z. B. "Europe/Berlin").
    let parts: Vec<&str> = id.rsplitn(3, '/').collect();
    if parts.len() >= 2 {
        return TimeZone::get(&format!("{}/{}", parts[1], parts[0])).ok();
    }
    None
}

// ---------------------------------------------------------------------------
// Termine

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub uid: String,
    pub summary: String,
    pub location: String,
    pub description: String,
    pub start: When,
    /// Ende (exklusiv). Ohne Angabe: Ganztägig ein Tag, sonst gleich Start.
    pub end: When,
    pub rrule: Option<String>,
    pub exdates: Vec<When>,
    /// Einzelne geänderte Wiederholungen (RECURRENCE-ID).
    pub overrides: bool,
    /// Die geänderten Wiederholungen selbst (verschoben, umbenannt, abgesagt).
    pub moved: Vec<Moved>,
}

/// Geänderte einzelne Wiederholung (`VEVENT` mit `RECURRENCE-ID`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Moved {
    /// Ursprünglicher Beginn der ersetzten Wiederholung.
    pub recurrence_id: When,
    pub start: When,
    pub end: When,
    pub summary: String,
    pub location: String,
    /// `STATUS:CANCELLED`: diese Wiederholung entfällt.
    pub cancelled: bool,
}

impl Event {
    pub fn all_day(&self) -> bool {
        matches!(self.start, When::Date(_))
    }

    /// Wiederkehrende Termine sind in dieser Etappe schreibgeschützt.
    pub fn recurring(&self) -> bool {
        self.rrule.is_some() || self.overrides
    }
}

/// Liest den ersten Termin (ohne RECURRENCE-ID) eines Kalenderobjekts.
pub fn event(text: &str) -> Result<Event> {
    let lines = parse(text)?;
    let ranges = component_ranges(&lines, "VEVENT");
    let mut overrides = false;
    let mut master = None;
    let mut moved = Vec::new();
    for r in &ranges {
        let own = own_lines(&lines, *r);
        if let Some(rid) = get(&own, "RECURRENCE-ID") {
            overrides = true;
            // Höchstens 1000 geänderte Wiederholungen je Termin.
            if moved.len() < 1000
                && let (Some(rid), Some((start, end))) = (When::parse(rid), span(&own))
            {
                let text_of =
                    |n: &str| get(&own, n).map(|l| unescape(&l.value)).unwrap_or_default();
                moved.push(Moved {
                    recurrence_id: rid,
                    start,
                    end,
                    summary: text_of("SUMMARY"),
                    location: text_of("LOCATION"),
                    cancelled: get(&own, "STATUS")
                        .is_some_and(|l| l.value.trim().eq_ignore_ascii_case("CANCELLED")),
                });
            }
        } else if master.is_none() {
            master = Some(own);
        }
    }
    let own = master.ok_or(Error::Unparsable)?;
    let (start, end) = span(&own).ok_or(Error::Unparsable)?;
    let text_of = |n: &str| get(&own, n).map(|l| unescape(&l.value)).unwrap_or_default();
    let mut exdates = Vec::new();
    for (_, l) in own.iter().filter(|(_, l)| l.name == "EXDATE") {
        for v in l.value.split(',') {
            let mut one = (*l).clone();
            one.value = v.to_owned();
            if let Some(w) = When::parse(&one) {
                exdates.push(w);
            }
        }
    }
    Ok(Event {
        uid: get(&own, "UID")
            .map(|l| clean_text(&l.value))
            .unwrap_or_default(),
        summary: text_of("SUMMARY"),
        location: text_of("LOCATION"),
        description: text_of("DESCRIPTION"),
        start,
        end,
        rrule: get(&own, "RRULE").map(|l| l.value.clone()),
        exdates,
        overrides,
        moved,
    })
}

/// Beginn und Ende (exklusiv) eines `VEVENT`. Ohne Ende: `DURATION`, sonst
/// ganztägig ein Tag bzw. gleich Beginn.
fn span(own: &[(usize, &Line)]) -> Option<(When, When)> {
    let start = get(own, "DTSTART").and_then(When::parse)?;
    let end = match get(own, "DTEND").and_then(When::parse) {
        Some(e) => e,
        None => match get(own, "DURATION").and_then(|l| duration(&l.value)) {
            Some(d) => start
                .civil()
                .checked_add(d)
                .map(|n| start.with_civil(n))
                .unwrap_or_else(|_| start.clone()),
            None => match &start {
                When::Date(d) => add_days(*d, 1)
                    .map(When::Date)
                    .unwrap_or_else(|| start.clone()),
                other => other.clone(),
            },
        },
    };
    Some((start, end))
}

/// ISO-8601-Dauer (`P1D`, `PT1H30M`, `P1W`), höchstens zehn Jahre.
fn duration(v: &str) -> Option<SignedDuration> {
    let v = v.trim();
    let (neg, v) = match v.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, v.strip_prefix('+').unwrap_or(v)),
    };
    let v = v.strip_prefix('P')?;
    let mut total: i64 = 0;
    let mut num = String::new();
    for c in v.chars() {
        match c {
            '0'..='9' => num.push(c),
            'T' => {}
            'W' | 'D' | 'H' | 'M' | 'S' => {
                let n: i64 = num.parse().ok()?;
                num.clear();
                let unit: i64 = match c {
                    'W' => 7 * 86400,
                    'D' => 86400,
                    'H' => 3600,
                    'M' => 60,
                    _ => 1,
                };
                total = total.checked_add(n.checked_mul(unit)?)?;
            }
            _ => return None,
        }
    }
    if total > 3650 * 86400 {
        return None;
    }
    Some(SignedDuration::from_secs(if neg { -total } else { total }))
}

/// Ein Vorkommen eines Termins (Sekunden seit 1970).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Occurrence {
    pub start: i64,
    pub end: i64,
    /// Bei geänderter Wiederholung: eigener Titel und Ort.
    pub summary: Option<String>,
    pub location: Option<String>,
}

#[derive(Debug, Default)]
struct Rule {
    freq: String,
    interval: i64,
    count: Option<usize>,
    until: Option<When>,
    byday: Vec<Weekday>,
    /// Weitere BY-Teile: nur das erste Vorkommen ist sicher darstellbar.
    unsupported: bool,
}

fn rule(v: &str) -> Rule {
    let mut r = Rule {
        interval: 1,
        ..Default::default()
    };
    for part in v.split(';') {
        let Some((k, val)) = part.split_once('=') else {
            continue;
        };
        match k.to_ascii_uppercase().as_str() {
            "FREQ" => r.freq = val.to_ascii_uppercase(),
            "INTERVAL" => r.interval = val.parse().unwrap_or(1).clamp(1, 1000),
            "COUNT" => r.count = val.parse().ok(),
            "UNTIL" => r.until = When::parse(&Line::new("UNTIL", val)),
            "BYDAY" => {
                for d in val.split(',') {
                    match weekday(d) {
                        Some(w) => r.byday.push(w),
                        None => r.unsupported = true,
                    }
                }
            }
            "WKST" => {}
            _ => r.unsupported = true,
        }
    }
    if !matches!(r.freq.as_str(), "DAILY" | "WEEKLY" | "MONTHLY" | "YEARLY") {
        r.unsupported = true;
    }
    if !r.byday.is_empty() && r.freq != "WEEKLY" {
        r.unsupported = true;
    }
    r
}

fn weekday(s: &str) -> Option<Weekday> {
    Some(match s.trim().to_ascii_uppercase().as_str() {
        "MO" => Weekday::Monday,
        "TU" => Weekday::Tuesday,
        "WE" => Weekday::Wednesday,
        "TH" => Weekday::Thursday,
        "FR" => Weekday::Friday,
        "SA" => Weekday::Saturday,
        "SU" => Weekday::Sunday,
        _ => return None,
    })
}

/// Gleicher Tag `months` Monate später; `None`, wenn es den Tag nicht gibt
/// (RFC 5545: solche Vorkommen entfallen).
fn add_months(d: Date, months: i64) -> Option<Date> {
    let total = (d.year() as i64) * 12 + (d.month() as i64 - 1) + months;
    let (y, m) = (total.div_euclid(12), total.rem_euclid(12) + 1);
    Date::new(i16::try_from(y).ok()?, m as i8, d.day()).ok()
}

/// Vorkommen im Bereich `[from, to)`. Zweiter Wert: Wiederholung nur
/// teilweise darstellbar (nicht unterstützte Regelteile).
/// Vorkommen im Bereich `[from, to)`. Geänderte Wiederholungen
/// (`RECURRENCE-ID`) ersetzen ihr ursprüngliches Vorkommen: verschoben mit
/// eigenem Titel und Ort, abgesagte entfallen.
pub fn occurrences(e: &Event, from: i64, to: i64, local: &TimeZone) -> (Vec<Occurrence>, bool) {
    let (mut out, partial) = series(e, from, to, local);
    if e.moved.is_empty() {
        return (out, partial);
    }
    let replaced: Vec<i64> = e
        .moved
        .iter()
        .map(|m| m.recurrence_id.epoch(local))
        .collect();
    out.retain(|o| !replaced.contains(&o.start));
    for m in &e.moved {
        if m.cancelled {
            continue;
        }
        let (s, end) = (m.start.epoch(local), m.end.epoch(local));
        if s < to && s + (end - s).max(1) > from {
            out.push(Occurrence {
                start: s,
                end: end.max(s),
                summary: Some(m.summary.clone()),
                location: Some(m.location.clone()),
            });
        }
    }
    out.sort_by_key(|o| o.start);
    out.truncate(MAX_OCCURRENCES);
    (out, partial)
}

/// Vorkommen der Serie ohne Rücksicht auf geänderte Wiederholungen.
fn series(e: &Event, from: i64, to: i64, local: &TimeZone) -> (Vec<Occurrence>, bool) {
    let s0 = e.start.epoch(local);
    let len = (e.end.epoch(local) - s0).max(0);
    let hit = |s: i64| s < to && s + len.max(1) > from;
    let Some(rr) = &e.rrule else {
        return (
            if hit(s0) {
                vec![Occurrence {
                    start: s0,
                    end: s0 + len,
                    summary: None,
                    location: None,
                }]
            } else {
                vec![]
            },
            false,
        );
    };
    let r = rule(rr);
    if r.unsupported {
        let first = if hit(s0) {
            vec![Occurrence {
                start: s0,
                end: s0 + len,
                summary: None,
                location: None,
            }]
        } else {
            vec![]
        };
        return (first, true);
    }
    let base = e.start.civil();
    let until = r.until.as_ref().map(|u| u.epoch(local));
    let ex: Vec<i64> = e.exdates.iter().map(|x| x.epoch(local)).collect();
    let mut out = Vec::new();
    let mut produced = 0usize;
    let mut step = 0i64;
    let mut steps = 0usize;
    'outer: loop {
        steps += 1;
        if steps > MAX_STEPS {
            break;
        }
        // Kandidaten dieses Schritts (bei WEEKLY mit BYDAY mehrere).
        let mut cands: Vec<DateTime> = Vec::new();
        let on = |d: Date| d.to_datetime(base.time());
        match r.freq.as_str() {
            "DAILY" => {
                let Some(d) = add_days(base.date(), step * r.interval) else {
                    break;
                };
                cands.push(on(d));
            }
            "WEEKLY" => {
                let Some(week) = add_days(base.date(), 7 * step * r.interval) else {
                    break;
                };
                if r.byday.is_empty() {
                    cands.push(on(week));
                } else {
                    let back = week.weekday().to_monday_zero_offset() as i64;
                    let Some(monday) = add_days(week, -back) else {
                        break;
                    };
                    let mut days = r.byday.clone();
                    days.sort_by_key(|d| d.to_monday_zero_offset());
                    days.dedup();
                    for d in days {
                        if let Some(date) = add_days(monday, d.to_monday_zero_offset() as i64) {
                            let c = on(date);
                            if c >= base {
                                cands.push(c);
                            }
                        }
                    }
                }
            }
            "MONTHLY" => {
                if let Some(d) = add_months(base.date(), step * r.interval) {
                    cands.push(on(d));
                }
            }
            _ => {
                if let Some(d) = add_months(base.date(), 12 * step * r.interval) {
                    cands.push(on(d));
                }
            }
        }
        step += 1;
        for c in cands {
            let s = e.start.with_civil(c).epoch(local);
            if until.is_some_and(|u| s > u) || s >= to {
                break 'outer;
            }
            produced += 1;
            if r.count.is_some_and(|n| produced > n) {
                break 'outer;
            }
            if !ex.contains(&s) && hit(s) {
                out.push(Occurrence {
                    start: s,
                    end: s + len,
                    summary: None,
                    location: None,
                });
                if out.len() >= MAX_OCCURRENCES {
                    break 'outer;
                }
            }
        }
    }
    (out, false)
}

/// Eingabe beim Anlegen oder Ändern eines Termins.
#[derive(Clone, Debug)]
pub struct EventInput {
    pub summary: String,
    pub location: String,
    pub description: String,
    pub timing: Timing,
}

#[derive(Clone, Debug)]
pub enum Timing {
    /// Ganztägig, Ende exklusiv.
    AllDay { start: Date, end: Date },
    /// Sekunden seit 1970 (UTC).
    Timed { start: i64, end: i64 },
}

fn check_text(s: &str, max: usize, multiline: bool, what: &'static str) -> Result<()> {
    if s.chars().count() > max
        || s.chars().any(|c| {
            (c.is_control() && !(multiline && (c == '\n' || c == '\r')))
                || crate::mime::is_bidi_control(c)
        })
    {
        return Err(Error::InvalidInput(what));
    }
    Ok(())
}

impl EventInput {
    pub fn validate(&self) -> Result<()> {
        if self.summary.trim().is_empty() {
            return Err(Error::InvalidInput("Titel fehlt"));
        }
        check_text(&self.summary, 300, false, "Titel ist zu lang oder ungültig")?;
        check_text(&self.location, 300, false, "Ort ist zu lang oder ungültig")?;
        check_text(
            &self.description,
            10_000,
            true,
            "Notiz ist zu lang oder ungültig",
        )?;
        match self.timing {
            Timing::AllDay { start, end } if end <= start => {
                Err(Error::InvalidInput("Ende liegt vor dem Beginn"))
            }
            Timing::Timed { start, end } if end < start => {
                Err(Error::InvalidInput("Ende liegt vor dem Beginn"))
            }
            Timing::Timed { start, end }
                if Timestamp::from_second(start).is_err()
                    || Timestamp::from_second(end).is_err() =>
            {
                Err(Error::InvalidInput("Zeitangabe ist ungültig"))
            }
            _ => Ok(()),
        }
    }
}

pub(crate) fn utc_stamp(t: i64) -> String {
    Timestamp::from_second(t)
        .unwrap_or(Timestamp::UNIX_EPOCH)
        .strftime("%Y%m%dT%H%M%SZ")
        .to_string()
}

/// Ganztägiger Zeitraum aus Formularwerten `YYYY-MM-DD` (Ende inklusiv).
pub fn all_day(start: &str, last: &str) -> Result<Timing> {
    let d = |s: &str| {
        Date::strptime("%Y-%m-%d", s.trim()).map_err(|_| Error::InvalidInput("Datum ist ungültig"))
    };
    let start = d(start)?;
    let end = add_days(d(last)?, 1).ok_or(Error::InvalidInput("Datum ist ungültig"))?;
    Ok(Timing::AllDay { start, end })
}

/// `YYYY-MM-DD` eines ganztägigen Zeitpunkts.
pub fn iso_date(w: &When) -> Option<String> {
    match w {
        When::Date(d) => Some(d.to_string()),
        _ => None,
    }
}

fn timing_lines(t: &Timing) -> Vec<Line> {
    match t {
        Timing::AllDay { start, end } => vec![
            Line::new("DTSTART", &start.strftime("%Y%m%d").to_string()).with_param("VALUE", "DATE"),
            Line::new("DTEND", &end.strftime("%Y%m%d").to_string()).with_param("VALUE", "DATE"),
        ],
        Timing::Timed { start, end } => vec![
            Line::new("DTSTART", &utc_stamp(*start)),
            Line::new("DTEND", &utc_stamp(*end)),
        ],
    }
}

/// Neues Kalenderobjekt.
pub fn new_event(uid: &str, input: &EventInput, now: i64) -> Result<String> {
    input.validate()?;
    let mut l = vec![
        Line::new("BEGIN", "VCALENDAR"),
        Line::new("VERSION", "2.0"),
        Line::new("PRODID", "-//Secure Mailclient//DE"),
        Line::new("BEGIN", "VEVENT"),
        Line::new("UID", uid),
        Line::new("DTSTAMP", &utc_stamp(now)),
        Line::new("SUMMARY", &escape(input.summary.trim())),
    ];
    l.extend(timing_lines(&input.timing));
    if !input.location.trim().is_empty() {
        l.push(Line::new("LOCATION", &escape(input.location.trim())));
    }
    if !input.description.trim().is_empty() {
        l.push(Line::new("DESCRIPTION", &escape(input.description.trim())));
    }
    l.push(Line::new("END", "VEVENT"));
    l.push(Line::new("END", "VCALENDAR"));
    Ok(write(&l))
}

/// HTML-Fassung der Notiz des Haupttermins (`X-ALT-DESC;FMTTYPE=text/html`,
/// u. a. Outlook/Exchange), entschlüsselt, aber noch nicht bereinigt (#173).
/// `None` ohne solche Angabe oder wenn sie leer ist.
pub fn html_description(raw: &str) -> Option<String> {
    let lines = parse(raw).ok()?;
    let range = master(&lines, true)?;
    let own = own_lines(&lines, range);
    let html = own
        .iter()
        .find(|(_, l)| {
            l.name == "X-ALT-DESC"
                && l.param("FMTTYPE")
                    .is_some_and(|t| t.trim().eq_ignore_ascii_case("text/html"))
        })
        .map(|(_, l)| unescape(&l.value))?;
    (!html.trim().is_empty()).then_some(html)
}

/// Ändert Titel, Zeit, Ort und Notiz eines bestehenden Termins. Nur Felder,
/// deren Inhalt sich ändert, werden neu geschrieben; alle anderen Angaben
/// (Erinnerungen, Teilnehmer, eigene Felder, Zeitzone) bleiben unverändert.
pub fn update_event(raw: &str, input: &EventInput, now: i64) -> Result<String> {
    input.validate()?;
    let current = event(raw)?;
    if current.recurring() {
        return Err(Error::InvalidInput(
            "Wiederkehrende Termine können noch nicht bearbeitet werden",
        ));
    }
    let mut lines = parse(raw)?;
    let utc = TimeZone::UTC;
    let same_time = match input.timing {
        Timing::AllDay { start, end } => {
            current.start == When::Date(start) && current.end == When::Date(end)
        }
        Timing::Timed { start, end } => {
            !current.all_day()
                && current.start.epoch(&utc) == start
                && current.end.epoch(&utc) == end
        }
    };
    let text = |name: &str, v: &str| -> Vec<Line> {
        if v.trim().is_empty() {
            vec![]
        } else {
            vec![Line::new(name, &escape(v.trim()))]
        }
    };
    if current.summary != input.summary.trim() {
        replace_field(
            &mut lines,
            true,
            &["SUMMARY"],
            &text("SUMMARY", &input.summary),
        )
        .ok_or(Error::Unparsable)?;
    }
    if current.location != input.location.trim() {
        replace_field(
            &mut lines,
            true,
            &["LOCATION"],
            &text("LOCATION", &input.location),
        )
        .ok_or(Error::Unparsable)?;
    }
    if current.description != input.description.trim() {
        // #173: Die HTML-Fassung (X-ALT-DESC) gehört zur alten Notiz; mit
        // neuer Notiz entfällt sie, sonst zeigte die Ansicht den alten Text.
        replace_field(
            &mut lines,
            true,
            &["DESCRIPTION", "X-ALT-DESC"],
            &text("DESCRIPTION", &input.description),
        )
        .ok_or(Error::Unparsable)?;
    }
    if !same_time {
        replace_field(
            &mut lines,
            true,
            &["DTSTART", "DTEND", "DURATION"],
            &timing_lines(&input.timing),
        )
        .ok_or(Error::Unparsable)?;
    }
    touch(&mut lines, true, now).ok_or(Error::Unparsable)?;
    Ok(write(&lines))
}

// ---------------------------------------------------------------------------
// Kontakte

/// Art einer Adresse oder Nummer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Home,
    Work,
    Cell,
    Other,
}

impl Kind {
    fn from_types(types: &str) -> Kind {
        let t = types.to_ascii_uppercase();
        if t.contains("CELL") || t.contains("MOBILE") {
            Kind::Cell
        } else if t.contains("WORK") {
            Kind::Work
        } else if t.contains("HOME") {
            Kind::Home
        } else {
            Kind::Other
        }
    }
    fn type_param(self) -> Option<&'static str> {
        match self {
            Kind::Home => Some("HOME"),
            Kind::Work => Some("WORK"),
            Kind::Cell => Some("CELL"),
            Kind::Other => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Entry {
    pub kind: Kind,
    pub value: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Contact {
    pub uid: String,
    pub full_name: String,
    pub given: String,
    pub family: String,
    pub org: String,
    pub emails: Vec<Entry>,
    pub phones: Vec<Entry>,
    pub note: String,
    /// `KEY`-Eigenschaften in Reihenfolge der vCard.
    pub keys: Vec<ContactKey>,
}

/// Höchstzahl `KEY`-Zeilen je Kontakt und Größe je Schlüssel.
pub const MAX_CONTACT_KEYS: usize = 10;
pub const MAX_CONTACT_KEY_BYTES: usize = 1024 * 1024;

/// Eine `KEY`-Eigenschaft (RFC 6350 Abschn. 6.8.1; vCard 3.0: RFC 2426
/// Abschn. 3.7.1). Entweder eingebettete Daten oder eine Adresse.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContactKey {
    /// Position unter den `KEY`-Zeilen (für „unverändert behalten“).
    pub index: usize,
    /// Eingebettete Schlüsseldaten (binär oder ASCII-Armor).
    pub data: Option<Vec<u8>>,
    /// Verweis (z. B. https), wird nicht automatisch abgerufen.
    pub uri: Option<String>,
    /// Medientyp, soweit angegeben (`application/pgp-keys`, `PGP`, …).
    pub media_type: Option<String>,
    /// OpenPGP laut Typ oder Inhalt.
    pub openpgp: bool,
}

/// Liest eine `KEY`-Zeile. `None` bei unlesbarem Inhalt (bleibt beim
/// Speichern trotzdem erhalten, weil nur geänderte Felder neu geschrieben
/// werden).
fn contact_key(index: usize, l: &Line) -> Option<ContactKey> {
    let value = l.value.trim();
    let types: Vec<String> = l
        .params
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("TYPE"))
        .flat_map(|(_, v)| v.split(','))
        .map(|t| t.trim().to_ascii_lowercase())
        .collect();
    let mut media = l.param("MEDIATYPE").map(|m| m.trim().to_ascii_lowercase());
    if media.is_none() {
        media = types
            .iter()
            .find(|t| t.as_str() == "pgp" || t.contains('/') || t.as_str() == "x509")
            .cloned();
    }
    let b64 = |v: &str| -> Option<Vec<u8>> {
        use base64::Engine;
        let clean: String = v.chars().filter(|c| !c.is_whitespace()).collect();
        if clean.len() > MAX_CONTACT_KEY_BYTES * 4 / 3 + 4 {
            return None;
        }
        base64::engine::general_purpose::STANDARD.decode(clean).ok()
    };
    let mut k = ContactKey {
        index,
        ..Default::default()
    };
    let encoding = l.param("ENCODING").map(|e| e.to_ascii_lowercase());
    if matches!(encoding.as_deref(), Some("b" | "base64")) {
        // vCard 3.0: Daten direkt im Wert.
        k.data = Some(b64(value)?);
    } else if let Some(rest) = value
        .get(..5)
        .filter(|p| p.eq_ignore_ascii_case("data:"))
        .map(|_| &value[5..])
    {
        // vCard 4.0: data-URI (RFC 2397).
        let (head, payload) = rest.split_once(',')?;
        let mut parts = head.split(';');
        let mt = parts.next().unwrap_or("").trim().to_ascii_lowercase();
        if !mt.is_empty() {
            media = Some(mt);
        }
        let is_b64 = parts.any(|p| p.trim().eq_ignore_ascii_case("base64"));
        k.data = Some(if is_b64 {
            b64(payload)?
        } else {
            percent_decode(payload)?
        });
    } else if value.contains("-----BEGIN PGP") {
        k.data = Some(unescape(value).into_bytes());
    } else if value.len() <= 2000 && !value.chars().any(char::is_control) {
        k.uri = Some(value.to_owned());
    } else {
        return None;
    }
    if k.data
        .as_ref()
        .is_some_and(|d| d.is_empty() || d.len() > MAX_CONTACT_KEY_BYTES)
    {
        return None;
    }
    let looks_pgp = k.data.as_ref().is_some_and(|d| {
        d.starts_with(b"-----BEGIN PGP")
            // Binär: erstes Paket ist ein öffentlicher Schlüssel (Tag 6).
            || d.first().is_some_and(|b| *b == 0x99 || *b == 0xc6 || *b == 0x98)
    });
    k.openpgp = match media.as_deref() {
        Some("pgp" | "application/pgp-keys" | "application/pgp") => true,
        Some(_) => false,
        None => looks_pgp || k.uri.as_ref().is_some_and(|u| u.ends_with(".asc")),
    };
    k.media_type = media;
    Some(k)
}

fn percent_decode(s: &str) -> Option<Vec<u8>> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let h = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(h, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    Some(out)
}

/// Neue `KEY`-Zeile im Format der vCard (`v4`: RFC 6350, sonst RFC 2426).
fn key_line(data: &[u8], v4: bool) -> Line {
    use base64::Engine;
    let b = base64::engine::general_purpose::STANDARD.encode(data);
    if v4 {
        Line::new("KEY", &format!("data:application/pgp-keys;base64,{b}"))
    } else {
        Line::new("KEY", &b)
            .with_param("TYPE", "PGP")
            .with_param("ENCODING", "b")
    }
}

fn types_of(l: &Line) -> String {
    l.params
        .iter()
        .filter(|(k, _)| k == "TYPE")
        .map(|(_, v)| v.as_str())
        .collect::<Vec<_>>()
        .join(",")
}

/// Liest den ersten Kontakt eines vCard-Objekts.
pub fn contact(text: &str) -> Result<Contact> {
    let lines = parse(text)?;
    let r = *component_ranges(&lines, "VCARD")
        .first()
        .ok_or(Error::Unparsable)?;
    let own = own_lines(&lines, r);
    let mut c = Contact::default();
    let mut key_index = 0;
    for (_, l) in own {
        match l.name.as_str() {
            "UID" => c.uid = clean_text(&l.value),
            "FN" => c.full_name = unescape(&l.value),
            "N" => {
                let p = components(&l.value);
                c.family = p.first().cloned().unwrap_or_default();
                c.given = p.get(1).cloned().unwrap_or_default();
            }
            "ORG" => c.org = components(&l.value).first().cloned().unwrap_or_default(),
            "NOTE" => c.note = unescape(&l.value),
            "EMAIL" if c.emails.len() < 50 => c.emails.push(Entry {
                kind: Kind::from_types(&types_of(l)),
                value: unescape(&l.value),
            }),
            "TEL" if c.phones.len() < 50 => c.phones.push(Entry {
                kind: Kind::from_types(&types_of(l)),
                value: unescape(l.value.trim_start_matches("tel:")),
            }),
            "KEY" => {
                if key_index < MAX_CONTACT_KEYS
                    && let Some(k) = contact_key(key_index, l)
                {
                    c.keys.push(k);
                }
                key_index += 1;
            }
            _ => {}
        }
    }
    if c.full_name.is_empty() {
        c.full_name = [c.given.as_str(), c.family.as_str()]
            .iter()
            .filter(|s| !s.is_empty())
            .copied()
            .collect::<Vec<_>>()
            .join(" ");
    }
    if c.full_name.is_empty() {
        c.full_name = c.org.clone();
    }
    if c.full_name.is_empty()
        && let Some(e) = c.emails.first()
    {
        c.full_name = e.value.clone();
    }
    Ok(c)
}

#[derive(Clone, Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContactInput {
    pub given: String,
    pub family: String,
    pub org: String,
    pub emails: Vec<Entry>,
    pub phones: Vec<Entry>,
    pub note: String,
    /// Schlüssel: `None` = unverändert. Sonst die gewünschte Liste.
    #[serde(default)]
    pub keys: Option<Vec<KeyInput>>,
}

/// Gewünschter Schlüssel eines Kontakts. Rohdaten nimmt die Oberfläche
/// nicht entgegen: entweder eine vorhandene `KEY`-Zeile (`keep`) oder ein
/// Schlüssel aus dem lokalen Schlüsselbund (`fingerprint`), dessen
/// öffentliche Daten der Befehl einsetzt (`data`).
#[derive(Clone, Debug, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyInput {
    #[serde(default)]
    pub keep: Option<usize>,
    #[serde(default)]
    pub fingerprint: Option<String>,
    #[serde(skip)]
    pub data: Option<Vec<u8>>,
}

impl ContactInput {
    pub fn validate(&self) -> Result<()> {
        if self.given.trim().is_empty()
            && self.family.trim().is_empty()
            && self.org.trim().is_empty()
        {
            return Err(Error::InvalidInput("Name oder Organisation fehlt"));
        }
        check_text(&self.given, 200, false, "Vorname ist zu lang oder ungültig")?;
        check_text(
            &self.family,
            200,
            false,
            "Nachname ist zu lang oder ungültig",
        )?;
        check_text(
            &self.org,
            200,
            false,
            "Organisation ist zu lang oder ungültig",
        )?;
        check_text(&self.note, 10_000, true, "Notiz ist zu lang oder ungültig")?;
        if self.emails.len() > 20 || self.phones.len() > 20 {
            return Err(Error::InvalidInput("Zu viele Einträge"));
        }
        for e in &self.emails {
            check_text(&e.value, 254, false, "E-Mail-Adresse ist ungültig")?;
            if !e.value.trim().is_empty() {
                crate::account::validate_email(e.value.trim())?;
            }
        }
        if let Some(keys) = &self.keys {
            if keys.len() > MAX_CONTACT_KEYS {
                return Err(Error::InvalidInput("Zu viele Schlüssel"));
            }
            for k in keys {
                let ok = match (&k.keep, &k.fingerprint) {
                    (Some(_), None) => true,
                    (None, Some(fp)) => {
                        (fp.len() == 40 || fp.len() == 64)
                            && fp.chars().all(|c| c.is_ascii_hexdigit())
                            && k.data
                                .as_ref()
                                .is_some_and(|d| !d.is_empty() && d.len() <= MAX_CONTACT_KEY_BYTES)
                    }
                    _ => false,
                };
                if !ok {
                    return Err(Error::InvalidInput("Schlüsselangabe ist ungültig"));
                }
            }
        }
        for p in &self.phones {
            check_text(&p.value, 50, false, "Telefonnummer ist ungültig")?;
            if !p
                .value
                .chars()
                .all(|c| c.is_ascii_digit() || " +-/()".contains(c))
            {
                return Err(Error::InvalidInput("Telefonnummer ist ungültig"));
            }
        }
        Ok(())
    }

    fn full_name(&self) -> String {
        let n = [self.given.trim(), self.family.trim()]
            .iter()
            .filter(|s| !s.is_empty())
            .copied()
            .collect::<Vec<_>>()
            .join(" ");
        if n.is_empty() {
            self.org.trim().to_owned()
        } else {
            n
        }
    }

    fn lines(&self) -> Vec<Line> {
        let mut l = vec![
            Line::new("FN", &escape(&self.full_name())),
            Line::new(
                "N",
                &format!(
                    "{};{};;;",
                    escape(self.family.trim()),
                    escape(self.given.trim())
                ),
            ),
        ];
        if !self.org.trim().is_empty() {
            l.push(Line::new("ORG", &escape(self.org.trim())));
        }
        for e in self.emails.iter().filter(|e| !e.value.trim().is_empty()) {
            let mut line =
                Line::new("EMAIL", &escape(e.value.trim())).with_param("TYPE", "INTERNET");
            if let Some(t) = e.kind.type_param() {
                line = line.with_param("TYPE", t);
            }
            l.push(line);
        }
        for p in self.phones.iter().filter(|p| !p.value.trim().is_empty()) {
            let mut line = Line::new("TEL", &escape(p.value.trim()));
            if let Some(t) = p.kind.type_param() {
                line = line.with_param("TYPE", t);
            }
            l.push(line);
        }
        if !self.note.trim().is_empty() {
            l.push(Line::new("NOTE", &escape(self.note.trim())));
        }
        l
    }
}

/// Neuer Kontakt (vCard 3.0, von allen gängigen Servern unterstützt).
pub fn new_contact(uid: &str, input: &ContactInput, now: i64) -> Result<String> {
    input.validate()?;
    let mut l = vec![
        Line::new("BEGIN", "VCARD"),
        Line::new("VERSION", "3.0"),
        Line::new("PRODID", "-//Secure Mailclient//DE"),
        Line::new("UID", uid),
        Line::new("REV", &utc_stamp(now)),
    ];
    l.extend(input.lines());
    for k in input.keys.iter().flatten() {
        match &k.data {
            Some(d) if k.keep.is_none() => l.push(key_line(d, false)),
            _ => return Err(Error::InvalidInput("Schlüsselangabe ist ungültig")),
        }
    }
    l.push(Line::new("END", "VCARD"));
    Ok(write(&l))
}

/// Ändert Name, Organisation, Adressen, Nummern und Notiz. Nur geänderte
/// Felder werden neu geschrieben; andere Angaben (Foto, Anschrift,
/// Geburtstag …) bleiben erhalten.
pub fn update_contact(raw: &str, input: &ContactInput, now: i64) -> Result<String> {
    input.validate()?;
    let current = contact(raw)?;
    let mut lines = parse(raw)?;
    let new = input.lines();
    let pick = |names: &[&str]| -> Vec<Line> {
        new.iter()
            .filter(|l| names.contains(&l.name.as_str()))
            .cloned()
            .collect()
    };
    let entries = |v: &[Entry]| -> Vec<Entry> {
        v.iter()
            .filter(|e| !e.value.trim().is_empty())
            .map(|e| Entry {
                kind: e.kind,
                value: e.value.trim().to_owned(),
            })
            .collect()
    };
    let changes: [(bool, &[&str]); 5] = [
        (
            current.given != input.given.trim()
                || current.family != input.family.trim()
                || current.full_name != input.full_name(),
            &["FN", "N"],
        ),
        (current.org != input.org.trim(), &["ORG"]),
        (
            entries(&current.emails) != entries(&input.emails),
            &["EMAIL"],
        ),
        (entries(&current.phones) != entries(&input.phones), &["TEL"]),
        (current.note != input.note.trim(), &["NOTE"]),
    ];
    for (changed, names) in changes {
        if changed {
            replace_field(&mut lines, false, names, &pick(names)).ok_or(Error::Unparsable)?;
        }
    }
    if let Some(keys) = &input.keys {
        let (s, e) = master(&lines, false).ok_or(Error::Unparsable)?;
        let existing: Vec<Line> = own_lines(&lines, (s, e))
            .into_iter()
            .filter(|(_, l)| l.name == "KEY")
            .map(|(_, l)| l.clone())
            .collect();
        // Unverändert: dieselben gelesenen Schlüssel in derselben Reihenfolge.
        let known: Vec<usize> = current.keys.iter().map(|k| k.index).collect();
        let unchanged = keys.len() == known.len()
            && keys
                .iter()
                .zip(&known)
                .all(|(k, i)| k.keep == Some(*i) && k.fingerprint.is_none());
        if !unchanged {
            let v4 = own_lines(&lines, (s, e))
                .iter()
                .any(|(_, l)| l.name == "VERSION" && l.value.trim() == "4.0");
            let mut new = Vec::with_capacity(keys.len());
            for k in keys {
                new.push(match (k.keep, &k.data) {
                    (Some(i), None) if known.contains(&i) => existing[i].clone(),
                    (None, Some(d)) => key_line(d, v4),
                    _ => return Err(Error::InvalidInput("Schlüsselangabe ist ungültig")),
                });
            }
            // Nicht gelesene KEY-Zeilen (z. B. andere Verfahren) bleiben stehen.
            new.extend(
                existing
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| !known.contains(i))
                    .map(|(_, l)| l.clone()),
            );
            replace_field(&mut lines, false, &["KEY"], &new).ok_or(Error::Unparsable)?;
        }
    }
    touch(&mut lines, false, now).ok_or(Error::Unparsable)?;
    Ok(write(&lines))
}

// ---------------------------------------------------------------------------
// Serien bearbeiten (Feature 36)

/// Häufigkeit einer einfachen Wiederholung.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Freq {
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

impl Freq {
    fn as_str(self) -> &'static str {
        match self {
            Freq::Daily => "DAILY",
            Freq::Weekly => "WEEKLY",
            Freq::Monthly => "MONTHLY",
            Freq::Yearly => "YEARLY",
        }
    }
}

/// Ende einer Wiederholung.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum RecurrenceEnd {
    Never,
    /// Letzter Tag (einschließlich), `YYYY-MM-DD`.
    Until {
        date: String,
    },
    Count {
        count: u32,
    },
}

/// Einfache Wiederholung, wie sie der Termin-Editor anbietet.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Recurrence {
    pub freq: Freq,
    pub interval: u32,
    pub end: RecurrenceEnd,
}

/// Wiederholung eines Termins für die Anzeige.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecurrenceInfo {
    /// Einfache Regel; `None` bei fremden, komplexeren Regeln.
    pub rule: Option<Recurrence>,
    /// Geänderte oder abgesagte Einzeltermine vorhanden.
    pub exceptions: bool,
}

/// Was beim Speichern eines wiederkehrenden Termins geändert wird.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditScope {
    /// Haupttermin (alle Vorkommen).
    Series,
    /// Nur das Vorkommen mit diesem Beginn (Sekunden).
    Occurrence { start: i64 },
}

fn invalid(m: &'static str) -> Error {
    Error::InvalidInput(m)
}

/// Einfache Regel aus einem RRULE-Wert (nur FREQ, INTERVAL, COUNT/UNTIL).
fn simple_rule(v: &str) -> Option<Recurrence> {
    let (mut freq, mut interval, mut end) = (None, 1u32, RecurrenceEnd::Never);
    for part in v.split(';').filter(|p| !p.is_empty()) {
        let (k, val) = part.split_once('=')?;
        match k.to_ascii_uppercase().as_str() {
            "FREQ" => {
                freq = Some(match val.to_ascii_uppercase().as_str() {
                    "DAILY" => Freq::Daily,
                    "WEEKLY" => Freq::Weekly,
                    "MONTHLY" => Freq::Monthly,
                    "YEARLY" => Freq::Yearly,
                    _ => return None,
                })
            }
            "INTERVAL" => interval = val.parse().ok().filter(|n| (1..=99).contains(n))?,
            "COUNT" if end == RecurrenceEnd::Never => {
                end = RecurrenceEnd::Count {
                    count: val.parse().ok().filter(|n| (1..=999).contains(n))?,
                }
            }
            "UNTIL" if end == RecurrenceEnd::Never => {
                let w = When::parse(&Line::new("UNTIL", val))?;
                end = RecurrenceEnd::Until {
                    date: w.civil().date().strftime("%Y-%m-%d").to_string(),
                }
            }
            _ => return None,
        }
    }
    Some(Recurrence {
        freq: freq?,
        interval,
        end,
    })
}

/// Wiederholung des Haupttermins; `None` bei einmaligen Terminen.
pub fn recurrence_info(raw: &str) -> Option<RecurrenceInfo> {
    let e = event(raw).ok()?;
    let rr = e.rrule.as_deref()?;
    Some(RecurrenceInfo {
        rule: simple_rule(rr),
        exceptions: e.overrides || !e.exdates.is_empty(),
    })
}

/// RRULE-Wert zu einer einfachen Regel (geprüft).
fn rrule_value(r: &Recurrence, start: &When) -> Result<String> {
    if !(1..=99).contains(&r.interval) {
        return Err(invalid("Wiederholung: Intervall 1 bis 99"));
    }
    let mut v = format!("FREQ={}", r.freq.as_str());
    if r.interval > 1 {
        v.push_str(&format!(";INTERVAL={}", r.interval));
    }
    match &r.end {
        RecurrenceEnd::Never => {}
        RecurrenceEnd::Count { count } => {
            if !(1..=999).contains(count) {
                return Err(invalid("Wiederholung: 1 bis 999 Termine"));
            }
            v.push_str(&format!(";COUNT={count}"));
        }
        RecurrenceEnd::Until { date } => {
            let d =
                Date::strptime("%Y-%m-%d", date).map_err(|_| invalid("Enddatum ist ungültig"))?;
            if d < start.civil().date() {
                return Err(invalid("Das Ende der Wiederholung liegt vor dem Beginn"));
            }
            // RFC 5545: UNTIL wie DTSTART als Datum, sonst in UTC.
            let until = match start {
                When::Date(_) => d.strftime("%Y%m%d").to_string(),
                _ => format!("{}T235959Z", d.strftime("%Y%m%d")),
            };
            v.push_str(&format!(";UNTIL={until}"));
        }
    }
    Ok(v)
}

/// Wert einer Zeitangabe im Format ihrer Art.
fn when_value(w: &When) -> String {
    match w {
        When::Date(d) => d.strftime("%Y%m%d").to_string(),
        When::Utc(t) => utc_stamp(t.as_second()),
        When::Zoned(n, _) | When::Floating(n) => n.strftime("%Y%m%dT%H%M%S").to_string(),
    }
}

/// Zeitpunkt `t` (Sekunden) in der Darstellung von `like` (gleiche Art und
/// Zeitzone); Ortszeit nach `local` bei Ortszeit-Terminen.
fn when_like(like: &When, t: i64, local: &TimeZone) -> Option<When> {
    let ts = Timestamp::from_second(t).ok()?;
    Some(match like {
        When::Date(_) => When::Date(local.to_datetime(ts).date()),
        When::Utc(_) => When::Utc(ts),
        When::Zoned(_, tz) => When::Zoned(tz.to_datetime(ts), tz.clone()),
        When::Floating(_) => When::Floating(local.to_datetime(ts)),
    })
}

/// Zeile mit Zeitangabe(n) um `delta` (Ortszeit der Angabe) verschieben;
/// Parameter (TZID, VALUE) bleiben.
fn shift_line(l: &Line, delta: SignedDuration) -> Line {
    let mut out = l.clone();
    let values: Vec<String> = l
        .value
        .split(',')
        .map(|v| {
            let mut one = l.clone();
            one.value = v.to_owned();
            When::parse(&one)
                .and_then(|w| {
                    let n = w.civil().checked_add(delta).ok()?;
                    Some(when_value(&w.with_civil(n)))
                })
                .unwrap_or_else(|| v.to_owned())
        })
        .collect();
    out.value = values.join(",");
    out
}

/// Bereiche der Ausnahmen (`VEVENT` mit `RECURRENCE-ID`).
fn override_ranges(lines: &[Line]) -> Vec<(usize, usize)> {
    component_ranges(lines, "VEVENT")
        .into_iter()
        .filter(|r| get(&own_lines(lines, *r), "RECURRENCE-ID").is_some())
        .collect()
}

/// Titel, Ort und Notiz eines Bereichs setzen (leer: entfernen).
fn set_texts(lines: &mut Vec<Line>, range: (usize, usize), input: &EventInput) {
    let names = ["SUMMARY", "LOCATION", "DESCRIPTION"];
    let remove: Vec<usize> = own_lines(lines, range)
        .iter()
        .filter(|(_, l)| names.contains(&l.name.as_str()))
        .map(|(i, _)| *i)
        .collect();
    for i in remove.into_iter().rev() {
        lines.remove(i);
    }
    let mut add = vec![Line::new("SUMMARY", &escape(input.summary.trim()))];
    for (n, v) in [
        ("LOCATION", &input.location),
        ("DESCRIPTION", &input.description),
    ] {
        if !v.trim().is_empty() {
            add.push(Line::new(n, &escape(v.trim())));
        }
    }
    // Nach BEGIN:VEVENT einfügen (Bereich hat sich ggf. verkürzt).
    let at = range.0 + 1;
    lines.splice(at..at, add);
}

/// Neue DTSTART/DTEND in der Darstellung des bisherigen Beginns.
fn timing_like(
    start: &When,
    timing: &Timing,
    local: &TimeZone,
    params: &[(String, String)],
) -> Result<Vec<Line>> {
    match (timing, start) {
        (Timing::AllDay { .. }, When::Date(_)) => Ok(timing_lines(timing)),
        (Timing::AllDay { .. }, _) | (Timing::Timed { .. }, When::Date(_)) => {
            Err(invalid("Bei Serien lässt sich „ganztägig“ nicht umstellen"))
        }
        (Timing::Timed { start: s, end: e }, like) => {
            let (Some(ws), Some(we)) = (when_like(like, *s, local), when_like(like, *e, local))
            else {
                return Err(invalid("Zeitangabe ist ungültig"));
            };
            let mk = |name: &str, w: &When| {
                let mut l = Line::new(name, &when_value(w));
                if matches!(w, When::Zoned(..)) {
                    l.params = params.to_vec();
                }
                l
            };
            Ok(vec![mk("DTSTART", &ws), mk("DTEND", &we)])
        }
    }
}

/// Ändert den Haupttermin einer Serie bzw. wandelt einen einmaligen Termin
/// in eine Serie um. `recurrence`: `None` = Wiederholung unverändert,
/// `Some(None)` = keine Wiederholung mehr (Ausnahmen entfallen),
/// `Some(Some(r))` = neue Regel. Verschiebt sich der Beginn, werden
/// Ausnahmen (RECURRENCE-ID) und EXDATE um denselben Betrag mitverschoben.
pub fn edit_series(
    raw: &str,
    input: &EventInput,
    recurrence: Option<Option<Recurrence>>,
    local: &TimeZone,
    now: i64,
) -> Result<String> {
    input.validate()?;
    let current = event(raw)?;
    let mut lines = parse(raw)?;
    let start_line = get(
        &own_lines(&lines, master(&lines, true).ok_or(Error::Unparsable)?),
        "DTSTART",
    )
    .cloned()
    .ok_or(Error::Unparsable)?;
    let new_timing = timing_like(&current.start, &input.timing, local, &start_line.params)?;
    let new_start = When::parse(&new_timing[0]).ok_or(Error::Unparsable)?;
    let delta = new_start.civil().duration_since(current.start.civil());

    // Titel, Ort, Notiz des Haupttermins.
    let m = master(&lines, true).ok_or(Error::Unparsable)?;
    set_texts(&mut lines, m, input);
    // Zeit.
    let m = master(&lines, true).ok_or(Error::Unparsable)?;
    if delta != SignedDuration::ZERO || when_value(&new_start) != when_value(&current.start) || {
        let old_end = get(&own_lines(&lines, m), "DTEND").and_then(When::parse);
        old_end.map(|w| when_value(&w)) != When::parse(&new_timing[1]).map(|w| when_value(&w))
    } {
        replace_field(
            &mut lines,
            true,
            &["DTSTART", "DTEND", "DURATION"],
            &new_timing,
        )
        .ok_or(Error::Unparsable)?;
    }
    if delta != SignedDuration::ZERO {
        // EXDATE des Haupttermins und RECURRENCE-ID der Ausnahmen.
        let m = master(&lines, true).ok_or(Error::Unparsable)?;
        let ex: Vec<usize> = own_lines(&lines, m)
            .iter()
            .filter(|(_, l)| l.name == "EXDATE")
            .map(|(i, _)| *i)
            .collect();
        for i in ex {
            lines[i] = shift_line(&lines[i], delta);
        }
        for r in override_ranges(&lines) {
            let rid: Vec<usize> = own_lines(&lines, r)
                .iter()
                .filter(|(_, l)| l.name == "RECURRENCE-ID")
                .map(|(i, _)| *i)
                .collect();
            for i in rid {
                lines[i] = shift_line(&lines[i], delta);
            }
        }
    }
    // Wiederholung.
    match recurrence {
        None => {}
        Some(Some(r)) => {
            let v = rrule_value(&r, &new_start)?;
            replace_field(&mut lines, true, &["RRULE"], &[Line::new("RRULE", &v)])
                .ok_or(Error::Unparsable)?;
        }
        Some(None) => {
            replace_field(&mut lines, true, &["RRULE", "RDATE", "EXDATE"], &[])
                .ok_or(Error::Unparsable)?;
            for (s, e) in override_ranges(&lines).into_iter().rev() {
                lines.drain(s..=e);
            }
        }
    }
    touch(&mut lines, true, now).ok_or(Error::Unparsable)?;
    Ok(write(&lines))
}

/// Ursprünglicher Beginn (RECURRENCE-ID) des Vorkommens, das der Kalender
/// mit `start` zeigt (auch einer schon verschobenen Ausnahme). Fehlt das
/// Vorkommen in der Serie: `NotFound`.
fn occurrence_rid(current: &Event, start: i64, local: &TimeZone) -> Result<When> {
    match current
        .moved
        .iter()
        .find(|m| m.start.epoch(local) == start || m.recurrence_id.epoch(local) == start)
    {
        Some(m) => Ok(m.recurrence_id.clone()),
        None => {
            let (occ, _) = series(current, start, start + 1, local);
            if !occ.iter().any(|o| o.start == start) {
                return Err(Error::NotFound);
            }
            when_like(&current.start, start, local).ok_or(Error::Unparsable)
        }
    }
}

/// Löscht nur ein Vorkommen einer Serie (#159): `EXDATE` mit dem
/// ursprünglichen Beginn (gleiche Form und Zeitzone wie `DTSTART`); eine
/// Ausnahme (RECURRENCE-ID) dieses Vorkommens entfällt. Der Haupttermin
/// bekommt neue `DTSTAMP`/`LAST-MODIFIED` und eine höhere `SEQUENCE`, damit
/// Teilnehmer die Änderung übernehmen. `start`: Beginn des Vorkommens, wie
/// der Kalender es zeigt.
pub fn delete_occurrence(raw: &str, start: i64, local: &TimeZone, now: i64) -> Result<String> {
    let current = event(raw)?;
    if !current.recurring() {
        return Err(invalid("Kein wiederkehrender Termin"));
    }
    let rid = occurrence_rid(&current, start, local)?;
    let mut lines = parse(raw)?;
    // Ausnahme dieses Vorkommens entfernen.
    if let Some(r) = override_ranges(&lines).into_iter().find(|r| {
        get(&own_lines(&lines, *r), "RECURRENCE-ID")
            .and_then(When::parse)
            .is_some_and(|w| w.epoch(local) == rid.epoch(local))
    }) {
        lines.drain(r.0..=r.1);
    }
    let m = master(&lines, true).ok_or(Error::Unparsable)?;
    let mut ex = Line::new("EXDATE", &when_value(&rid));
    if !matches!(rid, When::Utc(_)) {
        ex.params = get(&own_lines(&lines, m), "DTSTART")
            .map(|l| l.params.clone())
            .unwrap_or_default();
    }
    // Direkt nach DTSTART des Haupttermins einfügen.
    let at = own_lines(&lines, m)
        .iter()
        .find(|(_, l)| l.name == "DTSTART")
        .map(|(i, _)| *i + 1)
        .ok_or(Error::Unparsable)?;
    lines.insert(at, ex);
    touch(&mut lines, true, now).ok_or(Error::Unparsable)?;
    Ok(write(&lines))
}

/// Ändert nur ein Vorkommen einer Serie (Ausnahme mit RECURRENCE-ID; eine
/// vorhandene Ausnahme wird überschrieben). `start`: Beginn des Vorkommens,
/// wie der Kalender es zeigt (auch einer schon verschobenen Ausnahme).
pub fn edit_occurrence(
    raw: &str,
    start: i64,
    input: &EventInput,
    local: &TimeZone,
    now: i64,
) -> Result<String> {
    input.validate()?;
    let current = event(raw)?;
    if !current.recurring() {
        return Err(invalid("Kein wiederkehrender Termin"));
    }
    if current.all_day() != matches!(input.timing, Timing::AllDay { .. }) {
        return Err(invalid("Bei Serien lässt sich „ganztägig“ nicht umstellen"));
    }
    let rid = occurrence_rid(&current, start, local)?;
    let mut lines = parse(raw)?;
    let m = master(&lines, true).ok_or(Error::Unparsable)?;
    let start_params = get(&own_lines(&lines, m), "DTSTART")
        .map(|l| l.params.clone())
        .unwrap_or_default();
    let mut rid_line = Line::new("RECURRENCE-ID", &when_value(&rid));
    if !matches!(rid, When::Utc(_)) {
        rid_line.params = start_params;
    }
    let seq = own_lines(&lines, m)
        .iter()
        .find(|(_, l)| l.name == "SEQUENCE")
        .and_then(|(_, l)| l.value.trim().parse::<u32>().ok())
        .unwrap_or(0)
        + 1;
    let fresh = |lines: &[Line], range: (usize, usize)| -> Vec<Line> {
        // Haupttermin bzw. alte Ausnahme ohne Zeit-, Text-, Regel- und
        // Verwaltungsfelder; Unterkomponenten (VALARM) bleiben.
        let drop = [
            "RRULE",
            "RDATE",
            "EXDATE",
            "EXRULE",
            "DTSTART",
            "DTEND",
            "DURATION",
            "SUMMARY",
            "LOCATION",
            "DESCRIPTION",
            "RECURRENCE-ID",
            "DTSTAMP",
            "LAST-MODIFIED",
            "SEQUENCE",
        ];
        let own: Vec<usize> = own_lines(lines, range)
            .iter()
            .filter(|(_, l)| drop.contains(&l.name.as_str()))
            .map(|(i, _)| *i)
            .collect();
        let mut body: Vec<Line> = lines[range.0 + 1..range.1]
            .iter()
            .enumerate()
            .filter(|(k, _)| !own.contains(&(range.0 + 1 + k)))
            .map(|(_, l)| l.clone())
            .collect();
        let mut head = vec![Line::new("BEGIN", "VEVENT"), rid_line.clone()];
        head.extend(timing_lines(&input.timing));
        head.push(Line::new("SUMMARY", &escape(input.summary.trim())));
        for (n, v) in [
            ("LOCATION", &input.location),
            ("DESCRIPTION", &input.description),
        ] {
            if !v.trim().is_empty() {
                head.push(Line::new(n, &escape(v.trim())));
            }
        }
        head.push(Line::new("DTSTAMP", &utc_stamp(now)));
        head.push(Line::new("LAST-MODIFIED", &utc_stamp(now)));
        head.push(Line::new("SEQUENCE", &seq.to_string()));
        head.append(&mut body);
        head.push(Line::new("END", "VEVENT"));
        head
    };
    let existing = override_ranges(&lines).into_iter().find(|r| {
        get(&own_lines(&lines, *r), "RECURRENCE-ID")
            .and_then(When::parse)
            .is_some_and(|w| w.epoch(local) == rid.epoch(local))
    });
    match existing {
        Some(r) => {
            let new = fresh(&lines, r);
            lines.splice(r.0..=r.1, new);
        }
        None => {
            let new = fresh(&lines, m);
            let at = m.1 + 1;
            lines.splice(at..at, new);
        }
    }
    Ok(write(&lines))
}

// ---------------------------------------------------------------------------
// Erinnerungen (VALARM)

/// Auslöser einer Erinnerung.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trigger {
    /// Sekunden relativ zum Beginn (negativ = vorher).
    Start(i64),
    /// Sekunden relativ zum Ende.
    End(i64),
    /// Fester Zeitpunkt (Sekunden seit 1970).
    At(i64),
}

/// Erinnerungen des Haupttermins (nur Anzeige und Ton; E-Mail-Erinnerungen
/// werden nicht ausgeführt). Höchstens 10.
pub fn alarms(raw: &str) -> Vec<Trigger> {
    let Ok(lines) = parse(raw) else {
        return Vec::new();
    };
    let Some(master) = master(&lines, true) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (s, e) in component_ranges(&lines[master.0..=master.1], "VALARM") {
        let r = (master.0 + s, master.0 + e);
        let own = own_lines(&lines, r);
        let action = get(&own, "ACTION").map(|l| l.value.trim().to_ascii_uppercase());
        if !matches!(action.as_deref(), Some("DISPLAY" | "AUDIO")) {
            continue;
        }
        let Some(t) = get(&own, "TRIGGER") else {
            continue;
        };
        let absolute = t
            .param("VALUE")
            .is_some_and(|v| v.eq_ignore_ascii_case("DATE-TIME"));
        let trigger = if absolute {
            t.value
                .trim()
                .strip_suffix('Z')
                .and_then(parse_datetime)
                .and_then(|dt| TimeZone::UTC.to_timestamp(dt).ok())
                .map(|ts| Trigger::At(ts.as_second()))
        } else {
            duration(&t.value).map(|d| {
                let secs = d.as_secs();
                if t.param("RELATED")
                    .is_some_and(|r| r.eq_ignore_ascii_case("END"))
                {
                    Trigger::End(secs)
                } else {
                    Trigger::Start(secs)
                }
            })
        };
        if let Some(tr) = trigger {
            out.push(tr);
        }
        if out.len() >= 10 {
            break;
        }
    }
    out
}

/// Erinnerung eines Termins, wie sie der Termin-Editor zeigt (Feature 38).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum AlarmChoice {
    /// Keine eigene Erinnerung: es gilt die Standard-Erinnerung.
    Default,
    /// Ausdrücklich keine Erinnerung (`ACTION:NONE`, RFC 9074).
    None,
    /// Eine Erinnerung so viele Minuten vor Beginn.
    Before { minutes: u32 },
    /// Andere Erinnerungen (z. B. vom Server); bleiben unverändert.
    Custom,
}

/// Wählbare Vorlaufzeiten in Minuten.
pub const ALARM_MINUTES: [u32; 4] = [15, 30, 60, 1440];

/// VALARM-Bereiche des Haupttermins (absolute Indizes).
fn master_alarms(lines: &[Line]) -> Vec<(usize, usize)> {
    let Some(m) = master(lines, true) else {
        return Vec::new();
    };
    component_ranges(&lines[m.0..=m.1], "VALARM")
        .into_iter()
        .map(|(s, e)| (m.0 + s, m.0 + e))
        .collect()
}

fn alarm_action(lines: &[Line], r: (usize, usize)) -> String {
    get(&own_lines(lines, r), "ACTION")
        .map(|l| l.value.trim().to_ascii_uppercase())
        .unwrap_or_default()
}

/// Aktuelle Erinnerung des Haupttermins.
pub fn alarm_choice(raw: &str) -> AlarmChoice {
    let Ok(lines) = parse(raw) else {
        return AlarmChoice::Default;
    };
    let ranges = master_alarms(&lines);
    if ranges.is_empty() {
        return AlarmChoice::Default;
    }
    if ranges.iter().all(|r| alarm_action(&lines, *r) == "NONE") {
        return AlarmChoice::None;
    }
    match alarms(raw).as_slice() {
        [Trigger::Start(secs)] if ranges.len() == 1 && *secs < 0 && secs % 60 == 0 => {
            let minutes = u32::try_from(-secs / 60).unwrap_or(0);
            if ALARM_MINUTES.contains(&minutes) {
                AlarmChoice::Before { minutes }
            } else {
                AlarmChoice::Custom
            }
        }
        _ => AlarmChoice::Custom,
    }
}

/// Termin hat ausdrücklich keine Erinnerung (nur `ACTION:NONE`): dann gilt
/// auch die Standard-Erinnerung nicht.
pub fn alarm_disabled(raw: &str) -> bool {
    alarm_choice(raw) == AlarmChoice::None
}

/// Setzt die Erinnerung des Haupttermins. `Default` und `None`/`Before`
/// ersetzen alle VALARMs des Haupttermins; `Custom` ändert nichts.
/// Ausnahmen einer Serie (RECURRENCE-ID) bleiben unberührt.
pub fn set_alarm(raw: &str, choice: AlarmChoice, now: i64) -> Result<String> {
    if choice == AlarmChoice::Custom || alarm_choice(raw) == choice {
        return Ok(raw.to_owned());
    }
    if let AlarmChoice::Before { minutes } = choice
        && !ALARM_MINUTES.contains(&minutes)
    {
        return Err(Error::InvalidInput("Erinnerung ist ungültig"));
    }
    let mut lines = parse(raw)?;
    master(&lines, true).ok_or(Error::Unparsable)?;
    for (s, e) in master_alarms(&lines).into_iter().rev() {
        lines.drain(s..=e);
    }
    let block: Vec<Line> = match choice {
        AlarmChoice::Before { minutes } => {
            let trigger = if minutes % 1440 == 0 {
                format!("-P{}D", minutes / 1440)
            } else if minutes % 60 == 0 {
                format!("-PT{}H", minutes / 60)
            } else {
                format!("-PT{minutes}M")
            };
            vec![
                Line::new("BEGIN", "VALARM"),
                Line::new("ACTION", "DISPLAY"),
                Line::new("DESCRIPTION", "Erinnerung"),
                Line::new("TRIGGER", &trigger),
                Line::new("END", "VALARM"),
            ]
        }
        AlarmChoice::None => {
            let mut t = Line::new("TRIGGER", "19760401T005545Z");
            t.params.push(("VALUE".into(), "DATE-TIME".into()));
            vec![
                Line::new("BEGIN", "VALARM"),
                Line::new("ACTION", "NONE"),
                t,
                Line::new("END", "VALARM"),
            ]
        }
        _ => Vec::new(),
    };
    let (_, end) = master(&lines, true).ok_or(Error::Unparsable)?;
    lines.splice(end..end, block);
    touch(&mut lines, true, now).ok_or(Error::Unparsable)?;
    Ok(write(&lines))
}

// ---------------------------------------------------------------------------
// Zusammenführen (Drei-Wege, je Feld)

/// Ergebnis des Zusammenführens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Merge {
    /// Ohne Widerspruch zusammengeführt. `changed = false`: Die Serverfassung
    /// enthält bereits alle eigenen Änderungen, es ist nichts zu senden.
    Clean { data: String, changed: bool },
    /// Dasselbe Feld wurde auf beiden Seiten unterschiedlich geändert.
    Conflict,
}

/// Bearbeitbare Felder je Art, jeweils als Gruppe von Eigenschaften.
const EVENT_FIELDS: &[&[&str]] = &[
    &["SUMMARY"],
    &["LOCATION"],
    &["DESCRIPTION"],
    &["DTSTART", "DTEND", "DURATION"],
];
const CONTACT_FIELDS: &[&[&str]] = &[&["FN", "N"], &["ORG"], &["EMAIL"], &["TEL"], &["NOTE"]];

/// Bereich des Haupteintrags: erster VEVENT ohne RECURRENCE-ID bzw. erste VCARD.
fn master(lines: &[Line], event: bool) -> Option<(usize, usize)> {
    let comp = if event { "VEVENT" } else { "VCARD" };
    component_ranges(lines, comp)
        .into_iter()
        .find(|r| !event || get(&own_lines(lines, *r), "RECURRENCE-ID").is_none())
}

/// Vergleichbare Zeile: Name, sortierte Parameter, Wert.
type FieldLine = (String, Vec<(String, String)>, String);

/// Vergleichbare Form einer Feldgruppe (ohne vCard-Gruppen, sortiert).
fn field_key(lines: &[Line], range: (usize, usize), names: &[&str]) -> Vec<FieldLine> {
    let mut v: Vec<_> = own_lines(lines, range)
        .into_iter()
        .filter(|(_, l)| names.contains(&l.name.as_str()))
        .map(|(_, l)| {
            let mut p: Vec<(String, String)> = l
                .params
                .iter()
                .map(|(k, v)| (k.clone(), v.to_ascii_uppercase()))
                .collect();
            p.sort();
            (l.name.clone(), p, l.value.clone())
        })
        .collect();
    v.sort();
    v
}

/// Ersetzt in `lines` die Feldgruppe durch die Zeilen aus `from`.
fn replace_field(lines: &mut Vec<Line>, event: bool, names: &[&str], from: &[Line]) -> Option<()> {
    let (s, e) = master(lines, event)?;
    let own = own_lines(lines, (s, e));
    let groups: Vec<String> = own
        .iter()
        .filter(|(_, l)| names.contains(&l.name.as_str()) && !l.group.is_empty())
        .map(|(_, l)| l.group.to_ascii_lowercase())
        .collect();
    let remove: Vec<usize> = own
        .iter()
        .filter(|(_, l)| {
            names.contains(&l.name.as_str())
                || (!l.group.is_empty() && groups.contains(&l.group.to_ascii_lowercase()))
        })
        .map(|(i, _)| *i)
        .collect();
    for i in remove.into_iter().rev() {
        lines.remove(i);
    }
    let (s, e) = master(lines, event)?;
    let at = if event { s + 1 } else { e };
    for (k, l) in from.iter().enumerate() {
        let mut l = l.clone();
        l.group.clear();
        lines.insert(at + k, l);
    }
    Some(())
}

/// Ersetzt Verwaltungsangaben (Zeitstempel, Folgenummer).
fn touch(lines: &mut Vec<Line>, event: bool, now: i64) -> Option<()> {
    let names: &[&str] = if event {
        &["DTSTAMP", "LAST-MODIFIED", "SEQUENCE"]
    } else {
        &["REV"]
    };
    let (s, e) = master(lines, event)?;
    let seq = own_lines(lines, (s, e))
        .iter()
        .find(|(_, l)| l.name == "SEQUENCE")
        .and_then(|(_, l)| l.value.trim().parse::<u32>().ok())
        .unwrap_or(0);
    let new: Vec<Line> = if event {
        vec![
            Line::new("DTSTAMP", &utc_stamp(now)),
            Line::new("LAST-MODIFIED", &utc_stamp(now)),
            Line::new("SEQUENCE", &(seq.saturating_add(1)).to_string()),
        ]
    } else {
        vec![Line::new("REV", &utc_stamp(now))]
    };
    replace_field(lines, event, names, &new)
}

/// Drei-Wege-Zusammenführung je Feld: `base` ist die Serverfassung, auf
/// der die eigene Änderung beruht; `theirs` die neue Serverfassung. Alle
/// übrigen Angaben kommen aus `theirs`. Wiederkehrende Termine werden nie
/// automatisch zusammengeführt.
pub fn merge(event: bool, base: &str, mine: &str, theirs: &str, now: i64) -> Result<Merge> {
    let (b, m, t) = (parse(base)?, parse(mine)?, parse(theirs)?);
    let (Some(rb), Some(rm), Some(rt)) = (master(&b, event), master(&m, event), master(&t, event))
    else {
        return Ok(Merge::Conflict);
    };
    if event {
        for x in [base, mine, theirs] {
            if event_recurring(x) {
                return Ok(Merge::Conflict);
            }
        }
    }
    let uid = |l: &[Line], r| get(&own_lines(l, r), "UID").map(|x| x.value.trim().to_owned());
    if uid(&m, rm) != uid(&t, rt) {
        return Ok(Merge::Conflict);
    }
    let fields = if event { EVENT_FIELDS } else { CONTACT_FIELDS };
    let mut out = t.clone();
    let mut changed = false;
    for names in fields {
        let (kb, km, kt) = (
            field_key(&b, rb, names),
            field_key(&m, rm, names),
            field_key(&t, rt, names),
        );
        if km == kb || km == kt {
            continue; // eigene Seite unverändert oder gleich: Serverfassung gilt
        }
        if kt != kb {
            return Ok(Merge::Conflict); // beide Seiten unterschiedlich geändert
        }
        let from: Vec<Line> = own_lines(&m, rm)
            .into_iter()
            .filter(|(_, l)| names.contains(&l.name.as_str()))
            .map(|(_, l)| l.clone())
            .collect();
        replace_field(&mut out, event, names, &from).ok_or(Error::Unparsable)?;
        changed = true;
    }
    if !changed {
        return Ok(Merge::Clean {
            data: theirs.to_owned(),
            changed: false,
        });
    }
    touch(&mut out, event, now).ok_or(Error::Unparsable)?;
    Ok(Merge::Clean {
        data: write(&out),
        changed: true,
    })
}

fn event_recurring(raw: &str) -> bool {
    event(raw).map(|e| e.recurring()).unwrap_or(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn berlin() -> TimeZone {
        TimeZone::get("Europe/Berlin").unwrap()
    }

    fn utc(y: i16, mo: i8, d: i8, h: i8, mi: i8) -> i64 {
        TimeZone::UTC
            .to_timestamp(DateTime::new(y, mo, d, h, mi, 0, 0).unwrap())
            .unwrap()
            .as_second()
    }

    const TERMIN: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTIMEZONE\r\nTZID:Europe/Berlin\r\nEND:VTIMEZONE\r\nBEGIN:VEVENT\r\nUID:t1@example.org\r\nDTSTART;TZID=Europe/Berlin:20261204T100000\r\nDTEND;TZID=Europe/Berlin:20261204T113000\r\nSUMMARY:Abstimmung\\, Angebot\r\nLOCATION:Raum 2\r\nDESCRIPTION:Zeile eins\\nZeile zwei mit einer sehr langen Beschreibung\r\n  die gefaltet wurde\r\nX-EIGEN:bleibt\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT15M\r\nDESCRIPTION:Erinnerung\r\nEND:VALARM\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

    #[test]
    fn termin_lesen() {
        let e = event(TERMIN).unwrap();
        assert_eq!(e.summary, "Abstimmung, Angebot");
        assert_eq!(e.location, "Raum 2");
        assert_eq!(
            e.description,
            "Zeile eins\nZeile zwei mit einer sehr langen Beschreibung die gefaltet wurde"
        );
        assert!(!e.all_day() && !e.recurring());
        // 10:00 Berlin (Winterzeit) = 09:00 UTC.
        let s = utc(2026, 12, 4, 9, 0);
        assert_eq!(e.start.epoch(&TimeZone::UTC), s);
        assert_eq!(e.end.epoch(&TimeZone::UTC) - s, 90 * 60);
    }

    #[test]
    fn termin_aendern_erhaelt_unbekanntes() {
        let input = EventInput {
            summary: "Neu; mit Zeichen, und \\".into(),
            location: String::new(),
            description: "a\nb".into(),
            timing: Timing::Timed {
                start: 1_800_000_000,
                end: 1_800_003_600,
            },
        };
        let out = update_event(TERMIN, &input, 1_799_000_000).unwrap();
        assert!(out.contains("X-EIGEN:bleibt"));
        assert!(out.contains("BEGIN:VALARM") && out.contains("TRIGGER:-PT15M"));
        assert!(out.contains("SEQUENCE:1"));
        assert!(!out.contains("Raum 2"));
        let e = event(&out).unwrap();
        assert_eq!(e.summary, "Neu; mit Zeichen, und \\");
        assert_eq!(e.description, "a\nb");
        assert_eq!(e.start.epoch(&berlin()), 1_800_000_000);
        // Erinnerungstext bleibt in VALARM, nicht als Termin-Notiz.
        assert!(out.contains("DESCRIPTION:Erinnerung"));
        // Zeilen höchstens 75 Bytes.
        assert!(out.split("\r\n").all(|l| l.len() <= 75));
    }

    #[test]
    fn neuer_ganztaegiger_termin() {
        let input = EventInput {
            summary: "Urlaub".into(),
            location: String::new(),
            description: String::new(),
            timing: all_day("2026-12-24", "2026-12-26").unwrap(),
        };
        let out = new_event("u1@example.org", &input, 0).unwrap();
        assert!(out.contains("DTSTART;VALUE=DATE:20261224"));
        let e = event(&out).unwrap();
        assert!(e.all_day());
        let (occ, _) = occurrences(&e, 0, 4_000_000_000, &berlin());
        assert_eq!(occ[0].end - occ[0].start, 3 * 86400);
        assert_eq!(iso_date(&e.end).as_deref(), Some("2026-12-27"));
        assert!(all_day("24.12.2026", "2026-12-26").is_err());
    }

    #[test]
    fn eingaben_werden_geprueft() {
        let base = EventInput {
            summary: "x".into(),
            location: String::new(),
            description: String::new(),
            timing: Timing::Timed { start: 10, end: 5 },
        };
        assert!(base.validate().is_err());
        let mut b = base.clone();
        b.timing = Timing::Timed { start: 5, end: 10 };
        b.summary = "a\u{202e}b".into();
        assert!(b.validate().is_err());
        b.summary = "a\r\nBEGIN:VEVENT".into();
        assert!(b.validate().is_err());
        b.summary = "   ".into();
        assert!(b.validate().is_err());
        // Zeilenumbrüche in der Notiz werden maskiert, nicht als Zeile übernommen.
        b.summary = "ok".into();
        b.description = "x\r\nEND:VEVENT\r\nBEGIN:VEVENT".into();
        let out = new_event("u", &b, 0).unwrap();
        assert_eq!(
            out.split("\r\n")
                .filter(|l| l.starts_with("BEGIN:"))
                .count(),
            2
        );
        assert_eq!(
            event(&out).unwrap().description,
            "x\nEND:VEVENT\nBEGIN:VEVENT"
        );
    }

    #[test]
    fn wiederholungen() {
        let raw = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:w\r\nDTSTART;TZID=Europe/Berlin:20261005T090000\r\nDTEND;TZID=Europe/Berlin:20261005T093000\r\nRRULE:FREQ=WEEKLY;BYDAY=MO,WE;COUNT=6\r\nEXDATE;TZID=Europe/Berlin:20261007T090000\r\nSUMMARY:Stand-up\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let e = event(raw).unwrap();
        assert!(e.recurring());
        let (o, partial) = occurrences(&e, 0, 4_000_000_000, &berlin());
        assert!(!partial);
        // 6 Termine (5.10., 7.10., 12.10., 14.10., 19.10., 21.10.) minus EXDATE.
        assert_eq!(o.len(), 5);
        // Zeitumstellung am 25.10.: 9:00 Ortszeit bleibt 9:00.
        let raw2 = raw.replace("COUNT=6", "COUNT=10");
        let (o2, _) = occurrences(&event(&raw2).unwrap(), 0, 4_000_000_000, &berlin());
        let last = Timestamp::from_second(o2.last().unwrap().start).unwrap();
        assert_eq!(
            berlin().to_datetime(last).strftime("%H:%M").to_string(),
            "09:00"
        );
        // Bereichsgrenzen.
        let from = utc(2026, 10, 12, 0, 0);
        let to = utc(2026, 10, 13, 0, 0);
        assert_eq!(occurrences(&e, from, to, &berlin()).0.len(), 1);
        // Nicht unterstützte Regel: nur erstes Vorkommen, markiert.
        let raw3 = raw.replace(
            "FREQ=WEEKLY;BYDAY=MO,WE;COUNT=6",
            "FREQ=MONTHLY;BYSETPOS=-1;BYDAY=FR",
        );
        let (o3, p3) = occurrences(&event(&raw3).unwrap(), 0, 4_000_000_000, &berlin());
        assert!(p3);
        assert_eq!(o3.len(), 1);
        // Endlos täglich: begrenzt.
        let raw4 = raw.replace("FREQ=WEEKLY;BYDAY=MO,WE;COUNT=6", "FREQ=DAILY");
        let (o4, _) = occurrences(&event(&raw4).unwrap(), 0, 4_000_000_000, &berlin());
        assert_eq!(o4.len(), MAX_OCCURRENCES);
        // Bearbeiten ist gesperrt.
        let input = EventInput {
            summary: "x".into(),
            location: String::new(),
            description: String::new(),
            timing: Timing::Timed { start: 0, end: 1 },
        };
        assert!(update_event(raw, &input, 0).is_err());
    }

    const KARTE: &str = "BEGIN:VCARD\r\nVERSION:3.0\r\nUID:k1\r\nFN:Bob Beispiel\r\nN:Beispiel;Bob;;;\r\nORG:Beispiel GmbH;Vertrieb\r\nEMAIL;TYPE=INTERNET;TYPE=WORK:bob@example.org\r\nitem1.EMAIL;TYPE=INTERNET:bob.privat@example.org\r\nitem1.X-ABLabel:Privat\r\nTEL;TYPE=CELL:+49 170 0000000\r\nPHOTO;ENCODING=b;TYPE=JPEG:AAAA\r\nNOTE:Erste Zeile\\nZweite\r\nEND:VCARD\r\n";

    #[test]
    fn kontakt_lesen() {
        let c = contact(KARTE).unwrap();
        assert_eq!(c.full_name, "Bob Beispiel");
        assert_eq!((c.given.as_str(), c.family.as_str()), ("Bob", "Beispiel"));
        assert_eq!(c.org, "Beispiel GmbH");
        assert_eq!(c.emails.len(), 2);
        assert_eq!(c.emails[0].kind, Kind::Work);
        assert_eq!(c.phones[0].kind, Kind::Cell);
        assert_eq!(c.note, "Erste Zeile\nZweite");
    }

    #[test]
    fn kontakt_aendern_erhaelt_foto_und_entfernt_gruppen() {
        let input = ContactInput {
            given: "Robert".into(),
            family: "Beispiel".into(),
            org: String::new(),
            emails: vec![Entry {
                kind: Kind::Home,
                value: "robert@example.org".into(),
            }],
            phones: vec![],
            note: String::new(),
            keys: None,
        };
        let out = update_contact(KARTE, &input, 0).unwrap();
        assert!(out.contains("PHOTO;ENCODING=b;TYPE=JPEG:AAAA"));
        assert!(!out.contains("X-ABLabel"));
        assert!(!out.contains("bob@example.org"));
        let c = contact(&out).unwrap();
        assert_eq!(c.full_name, "Robert Beispiel");
        assert_eq!(c.emails.len(), 1);
        assert_eq!(c.emails[0].kind, Kind::Home);
        assert!(out.ends_with("END:VCARD\r\n"));
    }

    #[test]
    fn kontakt_eingaben_werden_geprueft() {
        let mut i = ContactInput {
            given: String::new(),
            family: String::new(),
            org: String::new(),
            emails: vec![],
            phones: vec![],
            note: String::new(),
            keys: None,
        };
        assert!(i.validate().is_err());
        i.given = "A".into();
        i.emails = vec![Entry {
            kind: Kind::Other,
            value: "keine-adresse".into(),
        }];
        assert!(i.validate().is_err());
        i.emails.clear();
        i.phones = vec![Entry {
            kind: Kind::Other,
            value: "123\r\nEND:VCARD".into(),
        }];
        assert!(i.validate().is_err());
    }

    #[test]
    fn grenzen_und_kaputte_eingaben() {
        assert!(parse(&"x".repeat(MAX_OBJECT + 1)).is_err());
        assert!(event("BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n").is_err());
        assert!(event("BEGIN:VEVENT\r\nDTSTART:kaputt\r\nEND:VEVENT\r\n").is_err());
        assert!(contact("garbage").is_err());
        // Bidi- und Steuerzeichen aus Serverdaten verschwinden.
        let e =
            event("BEGIN:VEVENT\r\nDTSTART:20261204\r\nSUMMARY:a\u{202e}b\u{7}c\r\nEND:VEVENT\r\n")
                .unwrap();
        assert_eq!(e.summary, "abc");
        // Parameter mit Anführungszeichen.
        let l = parse("DTSTART;TZID=\"Europe/Berlin\";X=\"a:b\":20261204T100000\r\n").unwrap();
        assert_eq!(l[0].param("TZID"), Some("Europe/Berlin"));
        assert_eq!(l[0].value, "20261204T100000");
        assert_eq!(
            tz_from_id("/mozilla.org/20050126_1/Europe/Berlin"),
            Some(berlin())
        );
        assert_eq!(tz_from_id("Nirgendwo/Gibts"), None);
        assert_eq!(local_zone("kaputt"), TimeZone::UTC);
    }

    fn feld_aendern(raw: &str, name: &str, value: &str) -> String {
        raw.lines()
            .map(|l| {
                if l.starts_with(&format!("{name}:")) || l.starts_with(&format!("{name};")) {
                    format!("{name}:{value}")
                } else {
                    l.to_owned()
                }
            })
            .collect::<Vec<_>>()
            .join("\r\n")
            + "\r\n"
    }

    #[test]
    fn zusammenfuehren_verschiedene_felder() {
        let base = TERMIN;
        let mine = feld_aendern(base, "SUMMARY", "Mein Titel");
        let theirs =
            feld_aendern(base, "LOCATION", "Raum 7").replace("X-EIGEN:bleibt", "X-EIGEN:server");
        let Merge::Clean { data, changed } = merge(true, base, &mine, &theirs, 0).unwrap() else {
            panic!("Konflikt erwartet nicht");
        };
        assert!(changed);
        let e = event(&data).unwrap();
        assert_eq!(e.summary, "Mein Titel");
        assert_eq!(e.location, "Raum 7");
        // Übrige Angaben aus der Serverfassung, Erinnerung bleibt.
        assert!(data.contains("X-EIGEN:server") && data.contains("TRIGGER:-PT15M"));
        assert!(data.contains("SEQUENCE:1"));
    }

    #[test]
    fn zusammenfuehren_widerspruch_und_gleich() {
        let base = TERMIN;
        let mine = feld_aendern(base, "SUMMARY", "A");
        let theirs = feld_aendern(base, "SUMMARY", "B");
        assert_eq!(
            merge(true, base, &mine, &theirs, 0).unwrap(),
            Merge::Conflict
        );
        // Beide gleich geändert: nichts zu senden.
        let same = feld_aendern(base, "SUMMARY", "A");
        assert!(matches!(
            merge(true, base, &mine, &same, 0).unwrap(),
            Merge::Clean { changed: false, .. }
        ));
        // Nur Server geändert: Serverfassung unverändert übernehmen.
        let only = feld_aendern(base, "LOCATION", "X");
        assert_eq!(
            merge(true, base, base, &only, 0).unwrap(),
            Merge::Clean {
                data: only.clone(),
                changed: false
            }
        );
        // Zeit auf beiden Seiten unterschiedlich: Widerspruch.
        let m2 = base.replace("T113000", "T120000");
        let t2 = base.replace("T113000", "T123000");
        assert_eq!(merge(true, base, &m2, &t2, 0).unwrap(), Merge::Conflict);
        // Wiederkehrend: nie automatisch.
        let rec = theirs.replace("SUMMARY:B", "SUMMARY:B\r\nRRULE:FREQ=DAILY");
        assert_eq!(
            merge(true, base, &feld_aendern(base, "LOCATION", "Y"), &rec, 0).unwrap(),
            Merge::Conflict
        );
        // Andere UID: Widerspruch.
        let fremd = only.replace("UID:t1@example.org", "UID:anders");
        assert_eq!(
            merge(true, base, &mine, &fremd, 0).unwrap(),
            Merge::Conflict
        );
    }

    #[test]
    fn kontakte_zusammenfuehren() {
        let base = KARTE;
        let input = ContactInput {
            given: "Bob".into(),
            family: "Beispiel".into(),
            org: "Beispiel GmbH".into(),
            emails: vec![
                Entry {
                    kind: Kind::Work,
                    value: "bob@example.org".into(),
                },
                Entry {
                    kind: Kind::Other,
                    value: "bob.privat@example.org".into(),
                },
            ],
            phones: vec![Entry {
                kind: Kind::Cell,
                value: "+49 170 1111111".into(),
            }],
            note: "Erste Zeile\nZweite".into(),
            keys: None,
        };
        let mine = update_contact(base, &input, 0).unwrap();
        let theirs = base.replace("NOTE:Erste Zeile\\nZweite", "NOTE:Vom Server");
        let Merge::Clean { data, changed } = merge(false, base, &mine, &theirs, 0).unwrap() else {
            panic!();
        };
        assert!(changed);
        let c = contact(&data).unwrap();
        assert_eq!(c.phones[0].value, "+49 170 1111111");
        assert_eq!(c.note, "Vom Server");
        assert!(data.contains("PHOTO;ENCODING=b;TYPE=JPEG:AAAA"));
        // Telefon auf beiden Seiten geändert: Widerspruch.
        let t2 = base.replace("+49 170 0000000", "+49 170 2222222");
        assert_eq!(merge(false, base, &mine, &t2, 0).unwrap(), Merge::Conflict);
    }

    #[test]
    fn erinnerungen_lesen() {
        assert_eq!(alarms(TERMIN), vec![Trigger::Start(-15 * 60)]);
        let raw = TERMIN.replace(
            "BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT15M",
            "BEGIN:VALARM\r\nACTION:EMAIL\r\nTRIGGER:-PT5M\r\nEND:VALARM\r\nBEGIN:VALARM\r\nACTION:AUDIO\r\nTRIGGER;RELATED=END:PT0S\r\nEND:VALARM\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER;VALUE=DATE-TIME:20261204T080000Z",
        );
        assert_eq!(
            alarms(&raw),
            vec![Trigger::End(0), Trigger::At(utc(2026, 12, 4, 8, 0))]
        );
        assert!(alarms("BEGIN:VEVENT\r\nDTSTART:20261204\r\nEND:VEVENT\r\n").is_empty());
        assert!(alarms("kaputt").is_empty());
    }

    // ------------------------------------------------------ vCard KEY

    const DATEN: &[u8] = b"\x99\x01\x0dSCHLUESSEL";

    fn b64(d: &[u8]) -> String {
        use base64::Engine;
        base64::engine::general_purpose::STANDARD.encode(d)
    }

    fn karte(version: &str, key: &str) -> String {
        format!(
            "BEGIN:VCARD\r\nVERSION:{version}\r\nUID:k1\r\nFN:Bob Beispiel\r\nN:Beispiel;Bob;;;\r\nEMAIL:bob@example.org\r\n{key}\r\nEND:VCARD\r\n"
        )
    }

    fn eingabe(keys: Option<Vec<KeyInput>>) -> ContactInput {
        ContactInput {
            given: "Bob".into(),
            family: "Beispiel".into(),
            org: String::new(),
            emails: vec![Entry {
                kind: Kind::Other,
                value: "bob@example.org".into(),
            }],
            phones: vec![],
            note: String::new(),
            keys,
        }
    }

    fn behalten(i: usize) -> KeyInput {
        KeyInput {
            keep: Some(i),
            ..Default::default()
        }
    }

    fn neu(d: &[u8]) -> KeyInput {
        KeyInput {
            fingerprint: Some("A".repeat(40)),
            data: Some(d.to_vec()),
            ..Default::default()
        }
    }

    fn key_zeilen(raw: &str) -> Vec<String> {
        // Entfaltet, nur KEY-Zeilen.
        raw.replace("\r\n ", "")
            .lines()
            .filter(|l| l.starts_with("KEY") || l.contains(".KEY"))
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn key_lesen_alle_formen() {
        // vCard 4.0: data-URI mit Medientyp und weiteren Parametern.
        let v4 = karte(
            "4.0",
            &format!("KEY;PREF=1:data:application/pgp-keys;base64,{}", b64(DATEN)),
        );
        let c = contact(&v4).unwrap();
        assert_eq!(c.keys.len(), 1);
        assert_eq!(c.keys[0].data.as_deref(), Some(DATEN));
        assert!(c.keys[0].openpgp);
        assert_eq!(
            c.keys[0].media_type.as_deref(),
            Some("application/pgp-keys")
        );
        // vCard 4.0: Adresse.
        let uri = karte(
            "4.0",
            "KEY;MEDIATYPE=application/pgp-keys:https://example.org/bob.asc",
        );
        let c = contact(&uri).unwrap();
        assert_eq!(
            c.keys[0].uri.as_deref(),
            Some("https://example.org/bob.asc")
        );
        assert!(c.keys[0].data.is_none() && c.keys[0].openpgp);
        // vCard 3.0: ENCODING=b, TYPE=PGP.
        let v3 = karte("3.0", &format!("KEY;TYPE=PGP;ENCODING=b:{}", b64(DATEN)));
        let c = contact(&v3).unwrap();
        assert_eq!(c.keys[0].data.as_deref(), Some(DATEN));
        assert!(c.keys[0].openpgp);
        // X.509 wird gelesen, aber nicht als OpenPGP behandelt.
        let x = karte(
            "3.0",
            &format!("KEY;TYPE=X509;ENCODING=b:{}", b64(b"0\x82zertifikat")),
        );
        assert!(!contact(&x).unwrap().keys[0].openpgp);
    }

    #[test]
    fn key_ungueltig_wird_uebersprungen() {
        for k in [
            "KEY;ENCODING=b:@@@kein-base64@@@".to_owned(),
            "KEY:data:application/pgp-keys;base64".to_owned(),
            "KEY:data:application/pgp-keys,%zz".to_owned(),
            "KEY;ENCODING=b:".to_owned(),
        ] {
            let c = contact(&karte("3.0", &k)).unwrap();
            assert!(c.keys.is_empty(), "{k}");
        }
        // Zu viele KEY-Zeilen: höchstens MAX_CONTACT_KEYS gelesen.
        let viele: Vec<String> = (0..MAX_CONTACT_KEYS + 3)
            .map(|i| format!("KEY:https://example.org/{i}.asc"))
            .collect();
        let c = contact(&karte("4.0", &viele.join("\r\n"))).unwrap();
        assert_eq!(c.keys.len(), MAX_CONTACT_KEYS);
    }

    #[test]
    fn key_unveraendert_bleibt_byte_gleich() {
        let zeile = format!("KEY;TYPE=PGP;ENCODING=b;X-EIGEN=1:{}", b64(DATEN));
        let raw = karte("3.0", &zeile);
        let vorher = key_zeilen(&write(&parse(&raw).unwrap()));
        // Name ändern, Schlüssel nicht anfassen (None oder dieselbe Liste).
        let mut i = eingabe(None);
        i.given = "Robert".into();
        let a = update_contact(&raw, &i, 1_796_000_000).unwrap();
        assert!(a.contains("VERSION:3.0") && a.contains("Robert"));
        assert_eq!(key_zeilen(&a), vorher);
        i.keys = Some(vec![behalten(0)]);
        let b = update_contact(&raw, &i, 1_796_000_000).unwrap();
        assert_eq!(key_zeilen(&b), vorher);
    }

    #[test]
    fn key_hinzufuegen_im_format_der_vcard() {
        let raw3 = karte("3.0", "NOTE:x");
        let a = update_contact(&raw3, &eingabe(Some(vec![neu(DATEN)])), 1).unwrap();
        assert_eq!(
            key_zeilen(&a),
            vec![format!("KEY;TYPE=PGP;ENCODING=b:{}", b64(DATEN))]
        );
        assert_eq!(contact(&a).unwrap().keys[0].data.as_deref(), Some(DATEN));
        let raw4 = karte("4.0", "NOTE:x");
        let b = update_contact(&raw4, &eingabe(Some(vec![neu(DATEN)])), 1).unwrap();
        assert_eq!(
            key_zeilen(&b),
            vec![format!(
                "KEY:data:application/pgp-keys;base64,{}",
                b64(DATEN)
            )]
        );
        assert_eq!(contact(&b).unwrap().keys[0].data.as_deref(), Some(DATEN));
        // Neuer Kontakt: vCard 3.0.
        let n = new_contact("u1", &eingabe(Some(vec![neu(DATEN)])), 1).unwrap();
        assert!(n.contains("VERSION:3.0"));
        assert_eq!(contact(&n).unwrap().keys[0].data.as_deref(), Some(DATEN));
    }

    #[test]
    fn key_entfernen_und_andere_zeilen_behalten() {
        let raw = karte(
            "4.0",
            &format!(
                "KEY:data:application/pgp-keys;base64,{}\r\nKEY;ENCODING=b:@@@\r\nKEY:https://example.org/b.asc",
                b64(DATEN)
            ),
        );
        let c = contact(&raw).unwrap();
        assert_eq!(
            c.keys.iter().map(|k| k.index).collect::<Vec<_>>(),
            vec![0, 2]
        );
        // Ersten entfernen, Adresse behalten; unlesbare Zeile bleibt stehen.
        let a = update_contact(&raw, &eingabe(Some(vec![behalten(2)])), 1).unwrap();
        let z = key_zeilen(&a);
        assert_eq!(z.len(), 2);
        assert_eq!(z[0], "KEY:https://example.org/b.asc");
        assert_eq!(z[1], "KEY;ENCODING=b:@@@");
        // Alle entfernen.
        let b = update_contact(&raw, &eingabe(Some(vec![])), 1).unwrap();
        assert_eq!(key_zeilen(&b), vec!["KEY;ENCODING=b:@@@".to_owned()]);
    }

    #[test]
    fn key_eingabe_wird_geprueft() {
        let raw = karte("3.0", "NOTE:x");
        // Unbekannte Position, Fingerabdruck ohne Daten, beides, keins, zu viele.
        let falsch = [
            vec![behalten(5)],
            vec![KeyInput {
                fingerprint: Some("A".repeat(40)),
                ..Default::default()
            }],
            vec![KeyInput {
                keep: Some(0),
                fingerprint: Some("A".repeat(40)),
                data: Some(DATEN.to_vec()),
            }],
            vec![KeyInput::default()],
            vec![KeyInput {
                fingerprint: Some("nicht-hex".into()),
                data: Some(DATEN.to_vec()),
                ..Default::default()
            }],
            (0..=MAX_CONTACT_KEYS).map(|_| neu(DATEN)).collect(),
        ];
        for keys in falsch {
            assert!(matches!(
                update_contact(&raw, &eingabe(Some(keys)), 1),
                Err(Error::InvalidInput(_))
            ));
        }
        // Neuer Kontakt kennt keine vorhandenen Zeilen.
        assert!(new_contact("u", &eingabe(Some(vec![behalten(0)])), 1).is_err());
    }
}
