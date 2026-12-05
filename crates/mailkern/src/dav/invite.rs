//! Kalenderdateien aus E-Mails: Import (`.ics`, `text/calendar`) und
//! Antworten auf Einladungen (iTIP, RFC 5546).
//!
//! Vertrauensgrenze: Die Datei stammt aus einer fremden Nachricht. Sie wird
//! nur hier im Kern gelesen, unter Grenzen für Größe, Zeilen und Anzahl der
//! Termine; nichts daraus wird ausgeführt oder nachgeladen. Gespeichert wird
//! je Termin (UID) ein neu geschriebenes Kalenderobjekt ohne `METHOD` und
//! ohne fremde Erinnerungen (`VALARM`), damit eine Einladung keine eigenen
//! Alarme oder Aktionen mitbringt.
//! Sicherer Fehlerzustand: Ungültige oder zu große Dateien werden mit einer
//! klaren Meldung abgelehnt; gespeichert wird nur, was der Nutzer in der
//! Vorschau ausgewählt hat.

use jiff::tz::TimeZone;
use serde::{Deserialize, Serialize};

use super::ical::{self, Line};
use super::store::normalize_email;
use crate::error::{Error, Result};

/// Höchstgröße einer Kalenderdatei.
pub const MAX_ICS: usize = ical::MAX_OBJECT;
/// Höchstzahl Termine (verschiedene UIDs) je Datei.
pub const MAX_EVENTS: usize = 100;
/// Höchstzahl angezeigter Teilnehmer je Termin.
const MAX_ATTENDEES: usize = 200;

/// Teilnehmer oder Organisator.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Person {
    pub email: String,
    pub name: String,
    /// Teilnahmestatus (`accepted`, `declined`, `tentative`, `needs-action`, …).
    pub status: String,
}

/// Ein Termin aus der Datei für die Vorschau.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportEvent {
    /// Position in der Datei (zum Auswählen beim Import).
    pub index: usize,
    pub uid: String,
    pub summary: String,
    pub location: String,
    pub description: String,
    pub all_day: bool,
    pub start: i64,
    pub end: i64,
    /// Ganztägig: `YYYY-MM-DD`, Ende exklusiv.
    pub start_date: Option<String>,
    pub end_date: Option<String>,
    pub recurring: bool,
    pub organizer: Option<Person>,
    pub attendees: Vec<Person>,
    /// Weitere Teilnehmer, die nicht aufgeführt sind (über der Grenze).
    pub more_attendees: usize,
}

/// Gelesene Kalenderdatei.
#[derive(Clone, Debug)]
pub struct Calendar {
    /// iTIP-Methode in Großbuchstaben (`REQUEST`, `CANCEL`, `PUBLISH`, …).
    pub method: Option<String>,
    pub events: Vec<ImportEvent>,
    /// Übersprungene, unlesbare Termine (z. B. ohne Beginn).
    pub skipped: usize,
    /// Je Termin das neu geschriebene Kalenderobjekt (gleiche Reihenfolge).
    objects: Vec<String>,
}

impl Calendar {
    /// Kalenderobjekt zum Termin Nummer `index`.
    pub fn object(&self, index: usize) -> Option<&str> {
        self.objects.get(index).map(String::as_str)
    }
}

fn invalid(msg: &'static str) -> Error {
    Error::InvalidInput(msg)
}

fn person(l: &Line) -> Option<Person> {
    let email = normalize_email(&ical::clean_text(&l.value));
    if email.is_empty() || email.len() > 254 || !email.contains('@') {
        return None;
    }
    Some(Person {
        email,
        name: l
            .param("CN")
            .map(ical::clean_text)
            .unwrap_or_default()
            .chars()
            .take(200)
            .collect(),
        status: l
            .param("PARTSTAT")
            .map(|s| ical::clean_text(s).to_ascii_lowercase())
            .filter(|s| s.len() <= 40)
            .unwrap_or_else(|| "needs-action".into()),
    })
}

/// Liest eine Kalenderdatei aus einer Nachricht.
///
/// Mehrere Termine werden nach UID getrennt; Ausnahmen wiederkehrender
/// Termine (`RECURRENCE-ID`) bleiben bei ihrem Haupttermin.
pub fn parse_ics(data: &[u8], local: &TimeZone) -> Result<Calendar> {
    if data.len() > MAX_ICS {
        return Err(invalid("Die Kalenderdatei ist zu groß (höchstens 1 MiB)."));
    }
    let data = data.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(data);
    let text = std::str::from_utf8(data)
        .map_err(|_| invalid("Die Kalenderdatei ist kein gültiger Text (UTF-8)."))?;
    let lines = ical::parse(text).map_err(|e| match e {
        Error::Unparsable => invalid("Die Kalenderdatei hat zu viele Zeilen."),
        other => other,
    })?;
    let cal = *ical::component_ranges(&lines, "VCALENDAR")
        .first()
        .ok_or(invalid("Die Datei ist keine Kalenderdatei."))?;
    let inner = &lines[cal.0..=cal.1];
    let own = ical::own_lines(&lines, cal);
    let method = ical::get(&own, "METHOD")
        .map(|l| ical::clean_text(&l.value).to_ascii_uppercase())
        .filter(|m| !m.is_empty() && m.len() <= 20);

    let zones = zones_of(inner);
    let groups = match group_by_uid(inner, MAX_EVENTS) {
        Some(g) => g,
        None => {
            return Err(invalid(
                "Die Kalenderdatei enthält zu viele Termine (höchstens 100).",
            ));
        }
    };
    if groups.is_empty() {
        return Err(invalid("Die Kalenderdatei enthält keine Termine."));
    }

    let mut events = Vec::new();
    let mut objects = Vec::new();
    let mut skipped = 0;
    for (uid, evs) in groups {
        let object = object_of(&zones, &evs);
        if object.len() > ical::MAX_OBJECT {
            skipped += 1;
            continue;
        }
        let Ok(e) = ical::event(&object) else {
            skipped += 1;
            continue;
        };
        // Teilnehmer aus dem Haupttermin (ohne RECURRENCE-ID).
        let master = evs
            .iter()
            .find(|ev| {
                let own = ical::own_lines(ev, (0, ev.len() - 1));
                ical::get(&own, "RECURRENCE-ID").is_none()
            })
            .unwrap_or(&evs[0]);
        let mown = ical::own_lines(master, (0, master.len() - 1));
        let all: Vec<Person> = mown
            .iter()
            .filter(|(_, l)| l.name == "ATTENDEE")
            .filter_map(|(_, l)| person(l))
            .collect();
        let more = all.len().saturating_sub(MAX_ATTENDEES);
        events.push(ImportEvent {
            index: events.len(),
            uid,
            start: e.start.epoch(local),
            end: e.end.epoch(local),
            start_date: ical::iso_date(&e.start),
            end_date: ical::iso_date(&e.end),
            all_day: e.all_day(),
            recurring: e.recurring(),
            organizer: ical::get(&mown, "ORGANIZER").and_then(person),
            attendees: all.into_iter().take(MAX_ATTENDEES).collect(),
            more_attendees: more,
            summary: e.summary,
            location: e.location,
            description: e.description,
        });
        objects.push(object);
    }
    if events.is_empty() {
        return Err(invalid("Die Kalenderdatei enthält keine lesbaren Termine."));
    }
    Ok(Calendar {
        method,
        events,
        skipped,
        objects,
    })
}

/// Alle Zeitzonen (`VTIMEZONE`) eines Kalenders; sie kommen in jedes Objekt.
pub(crate) fn zones_of(inner: &[Line]) -> Vec<Line> {
    let mut zones: Vec<Line> = Vec::new();
    for (s, e) in ical::component_ranges(inner, "VTIMEZONE") {
        zones.extend_from_slice(&inner[s..=e]);
    }
    zones
}

/// Termine nach UID gruppiert, in der Reihenfolge der Datei. Ausnahmen
/// wiederkehrender Termine (`RECURRENCE-ID`) bleiben bei ihrem Haupttermin;
/// fremde Erinnerungen (`VALARM`) werden entfernt; ohne UID wird eine
/// vergeben. `None`, wenn es mehr als `max` Termine sind.
pub(crate) fn group_by_uid(inner: &[Line], max: usize) -> Option<Vec<(String, Vec<Vec<Line>>)>> {
    let mut groups: Vec<(String, Vec<Vec<Line>>)> = Vec::new();
    for (s, e) in ical::component_ranges(inner, "VEVENT") {
        let mut ev: Vec<Line> = inner[s..=e].to_vec();
        strip_component(&mut ev, "VALARM");
        let own = ical::own_lines(&ev, (0, ev.len() - 1));
        let uid: String = ical::get(&own, "UID")
            .map(|l| ical::clean_text(&l.value))
            .unwrap_or_default()
            .chars()
            .take(255)
            .collect();
        let uid = if uid.is_empty() {
            // Ohne UID: eigene vergeben (jeder Termin für sich).
            let u = format!("{}@secure-mail-client", super::new_uid());
            ev.insert(1, Line::new("UID", &u));
            u
        } else {
            uid
        };
        match groups.iter_mut().find(|(u, _)| *u == uid) {
            Some((_, v)) => v.push(ev),
            None => {
                if groups.len() >= max {
                    return None;
                }
                groups.push((uid, vec![ev]));
            }
        }
    }
    Some(groups)
}

/// Ein Kalenderobjekt aus Zeitzonen und den Teilen eines Termins.
pub(crate) fn object_of(zones: &[Line], evs: &[Vec<Line>]) -> String {
    let mut out = vec![
        Line::new("BEGIN", "VCALENDAR"),
        Line::new("VERSION", "2.0"),
        Line::new("PRODID", "-//secure-mail-client//Kalender//DE"),
    ];
    out.extend(zones.iter().cloned());
    for ev in evs {
        out.extend(ev.iter().cloned());
    }
    out.push(Line::new("END", "VCALENDAR"));
    ical::write(&out)
}

/// Entfernt alle Unterkomponenten `comp` (z. B. `VALARM`).
fn strip_component(lines: &mut Vec<Line>, comp: &str) {
    while let Some(&(s, e)) = ical::component_ranges(lines, comp).first() {
        lines.drain(s..=e);
    }
    // Unvollständige Unterkomponente (BEGIN ohne END): bis vor das Ende der
    // umgebenden Komponente entfernen, damit nichts davon übrig bleibt.
    let is = |l: &Line, kw: &str| l.name == kw && l.value.trim().eq_ignore_ascii_case(comp);
    while let Some(i) = lines.iter().position(|l| is(l, "BEGIN")) {
        let stop = lines[i + 1..]
            .iter()
            .position(|l| is(l, "END"))
            .map(|p| i + 1 + p + 1)
            .unwrap_or_else(|| lines.len().saturating_sub(1).max(i + 1));
        lines.drain(i..stop.min(lines.len()));
    }
    lines.retain(|l| !is(l, "END"));
}

// ---------------------------------------------------------------------------
// Antworten auf Einladungen

/// Antwort auf eine Einladung.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Response {
    Accepted,
    Tentative,
    Declined,
}

impl Response {
    pub fn partstat(self) -> &'static str {
        match self {
            Response::Accepted => "ACCEPTED",
            Response::Tentative => "TENTATIVE",
            Response::Declined => "DECLINED",
        }
    }

    /// Betreff-Präfix der Antwortnachricht.
    pub fn subject_prefix(self) -> &'static str {
        match self {
            Response::Accepted => "Zugesagt",
            Response::Tentative => "Vorbehaltlich zugesagt",
            Response::Declined => "Abgesagt",
        }
    }

    /// Termin danach im Kalender speichern?
    pub fn stores(self) -> bool {
        !matches!(self, Response::Declined)
    }
}

/// Ob eine Einladung beantwortet werden kann: Methode `REQUEST` und die
/// eigene Adresse steht in der Teilnehmerliste. Gibt die Adresse zurück,
/// unter der man eingeladen ist.
pub fn invited_as<'a>(cal: &Calendar, event: &ImportEvent, own: &'a [String]) -> Option<&'a str> {
    if cal.method.as_deref() != Some("REQUEST") || event.organizer.is_none() {
        return None;
    }
    own.iter().map(String::as_str).find(|o| {
        let o = normalize_email(o);
        event.attendees.iter().any(|a| a.email == o)
    })
}

fn is_attendee(l: &Line, me: &str) -> bool {
    l.name == "ATTENDEE" && normalize_email(&ical::clean_text(&l.value)) == me
}

/// Kalenderobjekt mit dem eigenen Teilnahmestatus (zum Speichern).
pub fn with_partstat(object: &str, me: &str, r: Response) -> Result<String> {
    let me = normalize_email(me);
    let mut lines = ical::parse(object)?;
    for l in lines.iter_mut().filter(|l| is_attendee(l, &me)) {
        l.params.retain(|(k, _)| k != "PARTSTAT" && k != "RSVP");
        l.params.push(("PARTSTAT".into(), r.partstat().into()));
    }
    Ok(ical::write(&lines))
}

/// iTIP-Antwort an den Organisator (`METHOD:REPLY`, RFC 5546 Abschn. 3.2.3):
/// UID, SEQUENCE, ORGANIZER und nur der eigene Teilnehmer mit Status.
pub fn reply(object: &str, me: &str, r: Response, now: i64) -> Result<String> {
    let me = normalize_email(me);
    let lines = ical::parse(object)?;
    let master = ical::component_ranges(&lines, "VEVENT")
        .into_iter()
        .find(|rg| ical::get(&ical::own_lines(&lines, *rg), "RECURRENCE-ID").is_none())
        .ok_or(Error::Unparsable)?;
    let own = ical::own_lines(&lines, master);
    let organizer = ical::get(&own, "ORGANIZER").ok_or(Error::Unparsable)?;
    let uid = ical::get(&own, "UID").ok_or(Error::Unparsable)?;
    let mut attendee = own
        .iter()
        .map(|(_, l)| *l)
        .find(|l| is_attendee(l, &me))
        .cloned()
        .ok_or(invalid(
            "Sie stehen nicht in der Teilnehmerliste dieser Einladung.",
        ))?;
    attendee.params.retain(|(k, _)| k == "CN" || k == "CUTYPE");
    attendee
        .params
        .push(("PARTSTAT".into(), r.partstat().into()));
    let mut ev = vec![
        Line::new("BEGIN", "VEVENT"),
        uid.clone(),
        Line::new("DTSTAMP", &ical::utc_stamp(now)),
    ];
    for name in ["SEQUENCE", "DTSTART", "DTEND", "SUMMARY"] {
        if let Some(l) = ical::get(&own, name) {
            ev.push(l.clone());
        }
    }
    ev.push(organizer.clone());
    ev.push(attendee);
    ev.push(Line::new("END", "VEVENT"));

    let mut out = vec![
        Line::new("BEGIN", "VCALENDAR"),
        Line::new("VERSION", "2.0"),
        Line::new("PRODID", "-//secure-mail-client//Kalender//DE"),
        Line::new("METHOD", "REPLY"),
    ];
    // Zeitzonen für DTSTART/DTEND mitgeben.
    for (s, e) in ical::component_ranges(&lines, "VTIMEZONE") {
        out.extend_from_slice(&lines[s..=e]);
    }
    out.extend(ev);
    out.push(Line::new("END", "VCALENDAR"));
    Ok(ical::write(&out))
}
