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
    /// Status aus einer automatisch übernommenen Antwort: `signed` (gültig
    /// signiert vom Teilnehmer) oder `unsigned`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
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
        via: l
            .param(VIA)
            .filter(|v| *v == "signed" || *v == "unsigned")
            .map(str::to_owned),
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

// ---------------------------------------------------------------------------
// Eigene Termine mit Teilnehmern (Organisator, RFC 5546 / iMIP RFC 6047)
//
// Vertrauensgrenze: Teilnehmeradressen kommen aus der Oberfläche und werden
// hier geprüft. Antworten (`METHOD:REPLY`) kommen aus fremden Nachrichten;
// übernommen wird nur der Teilnahmestatus, und nur unter den Bedingungen in
// `apply_reply`. Alles andere aus der Antwort wird verworfen.

/// Parameter: Folgenummer der letzten an diesen Teilnehmer gesendeten
/// Einladung. Ältere Antworten werden nicht übernommen.
const SENT_SEQ: &str = "X-SMC-SEQ";
/// Parameter: Herkunft eines automatisch übernommenen Status.
const VIA: &str = "X-SMC-REPLY";
/// Höchstzahl Teilnehmer, die eingeladen werden können.
pub const MAX_INVITEES: usize = 100;
/// Status, die eine Antwort setzen darf.
const REPLY_STATES: [&str; 3] = ["ACCEPTED", "TENTATIVE", "DECLINED"];

/// Organisator eines eigenen Termins (Adresse und Name des Mailkontos).
#[derive(Clone, Debug)]
pub struct Organizer {
    pub email: String,
    pub name: String,
}

/// Organisator, Teilnehmer und Folgenummer eines Kalenderobjekts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct People {
    pub organizer: Option<Person>,
    pub attendees: Vec<Person>,
    pub sequence: u32,
}

fn master(lines: &[Line]) -> Option<(usize, usize)> {
    ical::component_ranges(lines, "VEVENT")
        .into_iter()
        .find(|r| ical::get(&ical::own_lines(lines, *r), "RECURRENCE-ID").is_none())
}

fn sequence_of(own: &[(usize, &Line)]) -> u32 {
    ical::get(own, "SEQUENCE")
        .and_then(|l| l.value.trim().parse().ok())
        .unwrap_or(0)
}

/// Liest Organisator und Teilnehmer des Haupttermins.
pub fn people(raw: &str) -> People {
    let Ok(lines) = ical::parse(raw) else {
        return People::default();
    };
    let Some(m) = master(&lines) else {
        return People::default();
    };
    let own = ical::own_lines(&lines, m);
    People {
        organizer: ical::get(&own, "ORGANIZER").and_then(person),
        attendees: own
            .iter()
            .filter(|(_, l)| l.name == "ATTENDEE")
            .filter_map(|(_, l)| person(l))
            .take(MAX_ATTENDEES)
            .collect(),
        sequence: sequence_of(&own),
    }
}

/// Reine Adresse aus einer Kopfzeile wie `Name <a@example.org>`.
pub fn sender_address(from: &str) -> String {
    let inner = match (from.rfind('<'), from.rfind('>')) {
        (Some(a), Some(b)) if a < b => &from[a + 1..b],
        _ => from,
    };
    normalize_email(inner)
}

fn valid_address(a: &str) -> bool {
    a.len() <= 254
        && !a
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || "<>\",;:\"".contains(c))
        && a.split_once('@')
            .is_some_and(|(l, d)| !l.is_empty() && d.contains('.') && !d.contains('@'))
}

/// Parameterwert ohne Anführungszeichen und Steuerzeichen.
fn param_text(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control() && *c != '"')
        .take(200)
        .collect::<String>()
        .trim()
        .to_owned()
}

fn set_param(l: &mut Line, key: &str, value: Option<&str>) {
    l.params.retain(|(k, _)| !k.eq_ignore_ascii_case(key));
    if let Some(v) = value {
        l.params.push((key.to_owned(), v.to_owned()));
    }
}

fn attendee_line(email: &str) -> Line {
    let mut l = Line::new("ATTENDEE", &format!("mailto:{email}"));
    l.params = vec![
        ("CUTYPE".into(), "INDIVIDUAL".into()),
        ("ROLE".into(), "REQ-PARTICIPANT".into()),
        ("PARTSTAT".into(), "NEEDS-ACTION".into()),
        ("RSVP".into(), "TRUE".into()),
        // Der Client verschickt selbst (iMIP); der CalDAV-Server nicht.
        ("SCHEDULE-AGENT".into(), "CLIENT".into()),
    ];
    l
}

/// Ergebnis beim Speichern eines eigenen Termins mit Teilnehmern.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InvitePlan {
    /// Zu speicherndes Kalenderobjekt.
    pub data: String,
    /// Bekommen eine Einladung (`METHOD:REQUEST`).
    pub request_to: Vec<String>,
    /// Bekommen eine Absage (`METHOD:CANCEL`, aus dem bisherigen Objekt).
    pub cancel_to: Vec<String>,
}

/// Prüft eine Teilnehmerliste: Adressen, keine Dubletten, ohne den
/// Organisator, höchstens `MAX_INVITEES`.
pub fn check_attendees(list: &[String], organizer: &str) -> Result<Vec<String>> {
    let org = normalize_email(organizer);
    let mut out: Vec<String> = Vec::new();
    for a in list {
        let a = normalize_email(&sender_address(a));
        if a.is_empty() || a == org || out.contains(&a) {
            continue;
        }
        if !valid_address(&a) {
            return Err(invalid("Eine Teilnehmeradresse ist ungültig."));
        }
        out.push(a);
    }
    if out.len() > MAX_INVITEES {
        return Err(invalid("Zu viele Teilnehmer (höchstens 100)."));
    }
    Ok(out)
}

/// Setzt Organisator und Teilnehmer in `data` (neues Objekt aus
/// `ical::new_event`/`update_event`) und ermittelt, wer welche Nachricht
/// bekommt. `old`: bisheriges Objekt (`None` bei neuem Termin).
///
/// - Neu oder Titel/Zeit/Ort/Notiz geändert: Einladung an alle Teilnehmer.
///   Bei geänderter Zeit gilt der Status wieder als offen.
/// - Sonst: Einladung nur an hinzugefügte Teilnehmer.
/// - Entfernte Teilnehmer bekommen eine Absage.
///
/// Nur der Organisator ändert Teilnehmer: Nennt das Objekt einen anderen
/// Organisator, wird abgelehnt.
pub fn plan_invites(
    old: Option<&str>,
    data: &str,
    organizer: &Organizer,
    attendees: &[String],
) -> Result<InvitePlan> {
    let org_email = normalize_email(&organizer.email);
    if !valid_address(&org_email) {
        return Err(invalid("Die Adresse des Organisators ist ungültig."));
    }
    let wanted = check_attendees(attendees, &org_email)?;
    let mut lines = ical::parse(data)?;
    let m = master(&lines).ok_or(Error::Unparsable)?;
    let own = ical::own_lines(&lines, m);
    if let Some(o) = ical::get(&own, "ORGANIZER")
        && normalize_email(&ical::clean_text(&o.value)) != org_email
    {
        return Err(invalid(
            "Teilnehmer kann nur der Organisator des Termins ändern.",
        ));
    }
    let current: Vec<(String, Line)> = own
        .iter()
        .filter(|(_, l)| l.name == "ATTENDEE")
        .map(|(_, l)| (normalize_email(&ical::clean_text(&l.value)), (*l).clone()))
        .collect();
    if wanted.is_empty() && current.is_empty() {
        return Ok(InvitePlan {
            data: data.to_owned(),
            request_to: Vec::new(),
            cancel_to: Vec::new(),
        });
    }
    let seq = sequence_of(&own);
    let has_seq = ical::get(&own, "SEQUENCE").is_some();
    let (content_changed, time_changed) = match old.map(ical::event) {
        None => (true, true),
        Some(Err(e)) => return Err(e),
        Some(Ok(before)) => {
            let after = ical::event(data)?;
            let time = before.start != after.start || before.end != after.end;
            // #159: Auch Änderungen an der Serie (Regel, ausgelassene oder
            // geänderte Vorkommen) gehen an die Teilnehmer, sonst bliebe
            // z. B. ein gelöschter Termin bei ihnen stehen.
            let series = before.rrule != after.rrule
                || before.exdates != after.exdates
                || before.moved != after.moved;
            (
                time || series
                    || before.summary != after.summary
                    || before.location != after.location
                    || before.description != after.description,
                time,
            )
        }
    };

    // Alte ORGANIZER/ATTENDEE-Zeilen raus, neue an den Anfang des Termins.
    let remove: Vec<usize> = own
        .iter()
        .filter(|(_, l)| l.name == "ATTENDEE" || l.name == "ORGANIZER")
        .map(|(i, _)| *i)
        .collect();
    for i in remove.into_iter().rev() {
        lines.remove(i);
    }
    let mut new_lines = Vec::new();
    if !wanted.is_empty() {
        let mut o = Line::new("ORGANIZER", &format!("mailto:{org_email}"));
        let name = param_text(&organizer.name);
        if !name.is_empty() {
            o.params.push(("CN".into(), name));
        }
        new_lines.push(o);
    }
    let mut request_to = Vec::new();
    for a in &wanted {
        let line = match current.iter().find(|(e, _)| e == a) {
            Some((_, l)) => {
                let mut l = l.clone();
                set_param(&mut l, "SCHEDULE-AGENT", Some("CLIENT"));
                if time_changed {
                    set_param(&mut l, "PARTSTAT", Some("NEEDS-ACTION"));
                    set_param(&mut l, "RSVP", Some("TRUE"));
                    set_param(&mut l, VIA, None);
                }
                if content_changed {
                    set_param(&mut l, SENT_SEQ, Some(&seq.to_string()));
                    request_to.push(a.clone());
                }
                l
            }
            None => {
                let mut l = attendee_line(a);
                set_param(&mut l, SENT_SEQ, Some(&seq.to_string()));
                request_to.push(a.clone());
                l
            }
        };
        new_lines.push(line);
    }
    if !has_seq {
        new_lines.push(Line::new("SEQUENCE", &seq.to_string()));
    }
    let (s, _) = master(&lines).ok_or(Error::Unparsable)?;
    for (k, l) in new_lines.into_iter().enumerate() {
        lines.insert(s + 1 + k, l);
    }
    Ok(InvitePlan {
        data: ical::write(&lines),
        request_to,
        cancel_to: current
            .into_iter()
            .map(|(e, _)| e)
            .filter(|e| !wanted.contains(e))
            .collect(),
    })
}

/// Ob `raw` ein eigener Termin mit Teilnehmern ist (Organisator ist eine
/// der eigenen Adressen). Gibt die Organisator-Adresse zurück.
pub fn own_organizer(raw: &str, own: &[String]) -> Option<String> {
    let p = people(raw);
    let org = p.organizer?.email;
    (!p.attendees.is_empty() && own.iter().any(|o| normalize_email(o) == org)).then_some(org)
}

/// Kalenderobjekt für den Versand: ohne Erinnerungen, ohne eigene und
/// Server-Parameter.
fn outgoing_lines(object: &str) -> Result<Vec<Line>> {
    let mut lines = ical::parse(object)?;
    strip_component(&mut lines, "VALARM");
    lines.retain(|l| l.name != "METHOD");
    for l in lines
        .iter_mut()
        .filter(|l| l.name == "ATTENDEE" || l.name == "ORGANIZER")
    {
        l.params.retain(|(k, _)| {
            !k.starts_with("X-SMC-") && k != "SCHEDULE-AGENT" && k != "SCHEDULE-STATUS"
        });
    }
    Ok(lines)
}

/// iTIP-Einladung (`METHOD:REQUEST`) aus einem eigenen Termin.
pub fn request(object: &str) -> Result<String> {
    let mut lines = outgoing_lines(object)?;
    let at = lines
        .iter()
        .position(|l| l.name == "VERSION")
        .ok_or(Error::Unparsable)?;
    lines.insert(at + 1, Line::new("METHOD", "REQUEST"));
    Ok(ical::write(&lines))
}

/// iTIP-Absage (`METHOD:CANCEL`) an die Teilnehmer `to` (RFC 5546 3.2.5).
pub fn cancel(object: &str, to: &[String], now: i64) -> Result<String> {
    let lines = outgoing_lines(object)?;
    let m = master(&lines).ok_or(Error::Unparsable)?;
    let own = ical::own_lines(&lines, m);
    let uid = ical::get(&own, "UID").ok_or(Error::Unparsable)?;
    let organizer = ical::get(&own, "ORGANIZER").ok_or(Error::Unparsable)?;
    let mut ev = vec![
        Line::new("BEGIN", "VEVENT"),
        uid.clone(),
        Line::new("DTSTAMP", &ical::utc_stamp(now)),
        Line::new("SEQUENCE", &sequence_of(&own).to_string()),
    ];
    for name in ["DTSTART", "DTEND", "SUMMARY"] {
        if let Some(l) = ical::get(&own, name) {
            ev.push(l.clone());
        }
    }
    ev.push(organizer.clone());
    for a in to {
        let a = normalize_email(a);
        let line = own
            .iter()
            .map(|(_, l)| *l)
            .find(|l| is_attendee(l, &a))
            .cloned()
            .unwrap_or_else(|| attendee_line(&a));
        let mut line = line;
        line.params
            .retain(|(k, _)| k == "CN" || k == "CUTYPE" || k == "ROLE");
        ev.push(line);
    }
    ev.push(Line::new("STATUS", "CANCELLED"));
    ev.push(Line::new("END", "VEVENT"));
    let mut out = vec![
        Line::new("BEGIN", "VCALENDAR"),
        Line::new("VERSION", "2.0"),
        Line::new("PRODID", "-//secure-mail-client//Kalender//DE"),
        Line::new("METHOD", "CANCEL"),
    ];
    for (s, e) in ical::component_ranges(&lines, "VTIMEZONE") {
        out.extend_from_slice(&lines[s..=e]);
    }
    out.extend(ev);
    out.push(Line::new("END", "VCALENDAR"));
    Ok(ical::write(&out))
}

/// Übernommene Antwort eines Teilnehmers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppliedReply {
    /// Neues Kalenderobjekt (nur der Status dieses Teilnehmers geändert).
    pub data: String,
    pub attendee: String,
    /// `accepted`, `tentative` oder `declined`.
    pub status: String,
}

/// UID der ersten Antwort (`METHOD:REPLY`) einer Kalenderdatei.
pub fn reply_uid(reply: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(reply.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(reply)).ok()?;
    if reply.len() > MAX_ICS {
        return None;
    }
    let lines = ical::parse(text).ok()?;
    let cal = *ical::component_ranges(&lines, "VCALENDAR").first()?;
    let method = ical::get(&ical::own_lines(&lines, cal), "METHOD")?;
    if !ical::clean_text(&method.value).eq_ignore_ascii_case("REPLY") {
        return None;
    }
    let m = master(&lines)?;
    ical::get(&ical::own_lines(&lines, m), "UID").map(|l| ical::clean_text(&l.value))
}

/// Übernimmt eine Antwort (`METHOD:REPLY`) in einen eigenen Termin.
///
/// Nur wenn alles zutrifft, sonst `Ok(None)` (nichts geändert):
/// - Methode `REPLY`, gleiche UID, genau ein `ATTENDEE` im Haupttermin,
/// - dieser Teilnehmer ist der Absender der Nachricht (`sender`) und steht
///   in der Teilnehmerliste des Termins,
/// - Organisator des Termins ist eine eigene Adresse (`own`),
/// - die Antwort bezieht sich nicht auf eine ältere Einladung (SEQUENCE),
/// - Status ist zugesagt, vorbehaltlich oder abgesagt.
///
/// Geändert wird nur `PARTSTAT` dieses Teilnehmers; vermerkt wird, ob die
/// Nachricht gültig vom Absender signiert war (`signed`).
pub fn apply_reply(
    object: &str,
    reply: &[u8],
    sender: &str,
    own: &[String],
    signed: bool,
) -> Result<Option<AppliedReply>> {
    if reply.len() > MAX_ICS {
        return Ok(None);
    }
    let Ok(text) = std::str::from_utf8(reply.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(reply)) else {
        return Ok(None);
    };
    let Ok(rl) = ical::parse(text) else {
        return Ok(None);
    };
    let Some(cal) = ical::component_ranges(&rl, "VCALENDAR").first().copied() else {
        return Ok(None);
    };
    let is_reply = ical::get(&ical::own_lines(&rl, cal), "METHOD")
        .is_some_and(|m| ical::clean_text(&m.value).eq_ignore_ascii_case("REPLY"));
    let Some(rm) = master(&rl) else {
        return Ok(None);
    };
    let rown = ical::own_lines(&rl, rm);
    let r_att: Vec<&Line> = rown
        .iter()
        .map(|(_, l)| *l)
        .filter(|l| l.name == "ATTENDEE")
        .collect();
    let [att] = r_att.as_slice() else {
        return Ok(None);
    };
    let email = normalize_email(&ical::clean_text(&att.value));
    let status = att
        .param("PARTSTAT")
        .map(|s| ical::clean_text(s).to_ascii_uppercase())
        .unwrap_or_default();
    let r_uid = ical::get(&rown, "UID").map(|l| ical::clean_text(&l.value));
    if !is_reply
        || email.is_empty()
        || email != sender_address(sender)
        || !REPLY_STATES.contains(&status.as_str())
    {
        return Ok(None);
    }

    let mut lines = ical::parse(object)?;
    let m = master(&lines).ok_or(Error::Unparsable)?;
    let own_l = ical::own_lines(&lines, m);
    let uid = ical::get(&own_l, "UID").map(|l| ical::clean_text(&l.value));
    let organizer =
        ical::get(&own_l, "ORGANIZER").map(|l| normalize_email(&ical::clean_text(&l.value)));
    let is_own = organizer.is_some_and(|o| own.iter().any(|x| normalize_email(x) == o));
    if uid.is_none() || uid != r_uid || !is_own {
        return Ok(None);
    }
    let Some(idx) = own_l
        .iter()
        .find(|(_, l)| is_attendee(l, &email))
        .map(|(i, _)| *i)
    else {
        return Ok(None);
    };
    let sent: u32 = lines[idx]
        .param(SENT_SEQ)
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    if sequence_of(&rown) < sent {
        return Ok(None);
    }
    let via = if signed { "signed" } else { "unsigned" };
    let l = &mut lines[idx];
    if l.param("PARTSTAT")
        .is_some_and(|p| p.eq_ignore_ascii_case(&status))
        && l.param(VIA) == Some(via)
    {
        return Ok(None);
    }
    set_param(l, "PARTSTAT", Some(&status));
    set_param(l, "RSVP", None);
    set_param(l, VIA, Some(via));
    Ok(Some(AppliedReply {
        data: ical::write(&lines),
        attendee: email,
        status: status.to_ascii_lowercase(),
    }))
}
