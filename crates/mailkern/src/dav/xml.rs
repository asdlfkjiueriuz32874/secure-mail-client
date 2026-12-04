//! WebDAV-Antworten (`multistatus`, RFC 4918) und Anfragen.
//!
//! Vertrauensgrenze: XML vom Server. quick-xml lädt keine externen
//! Entitäten und wertet keine DTD aus; nur die fünf vordefinierten
//! Entitäten und Zeichenreferenzen werden aufgelöst. Tiefe und Anzahl der
//! Antworten sind begrenzt.

use quick_xml::NsReader;
use quick_xml::events::Event;
use quick_xml::name::ResolveResult;

use crate::error::{Error, Result};

pub const DAV: &str = "DAV:";
pub const CALDAV: &str = "urn:ietf:params:xml:ns:caldav";
pub const CARDDAV: &str = "urn:ietf:params:xml:ns:carddav";
pub const CS: &str = "http://calendarserver.org/ns/";
pub const ICAL: &str = "http://apple.com/ns/ical/";

const MAX_DEPTH: usize = 64;
const MAX_RESPONSES: usize = 20_000;

/// Name eines Elements: Namensraum und lokaler Name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Name {
    pub ns: String,
    pub local: String,
}

impl Name {
    pub fn is(&self, ns: &str, local: &str) -> bool {
        self.ns == ns && self.local == local
    }
}

/// Wert einer Eigenschaft.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Prop {
    /// Gesamter Text (bei Kalender- und Adressdaten der Inhalt).
    pub text: String,
    /// Enthaltene `href`-Elemente.
    pub hrefs: Vec<String>,
    /// Direkte Kindelemente (z. B. bei `resourcetype`).
    pub children: Vec<Name>,
    /// `name`-Attribute von `comp`-Elementen (`supported-calendar-component-set`).
    pub comps: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Response {
    pub href: String,
    /// Status der ganzen Antwort (z. B. 404 bei gelöschten Einträgen).
    pub status: Option<u16>,
    /// Eigenschaften mit Status 200.
    pub props: Vec<(Name, Prop)>,
}

impl Response {
    pub fn prop(&self, ns: &str, local: &str) -> Option<&Prop> {
        self.props
            .iter()
            .find(|(n, _)| n.is(ns, local))
            .map(|(_, p)| p)
    }

    pub fn has_type(&self, ns: &str, local: &str) -> bool {
        self.prop(DAV, "resourcetype")
            .is_some_and(|p| p.children.iter().any(|c| c.is(ns, local)))
    }

    pub fn text(&self, ns: &str, local: &str) -> Option<String> {
        self.prop(ns, local)
            .map(|p| p.text.trim().to_owned())
            .filter(|t| !t.is_empty())
    }
}

/// Statuszeile `HTTP/1.1 200 OK` → 200.
fn status_code(s: &str) -> Option<u16> {
    s.split_whitespace().nth(1)?.parse().ok()
}

fn entity(name: &str) -> Option<char> {
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        _ => return None,
    })
}

/// Liest eine `multistatus`-Antwort.
pub fn multistatus(body: &[u8]) -> Result<Vec<Response>> {
    let text = std::str::from_utf8(body).map_err(|_| Error::Protocol)?;
    let mut r = NsReader::from_str(text);
    let mut stack: Vec<Name> = Vec::new();
    let mut out: Vec<Response> = Vec::new();
    let mut cur: Option<Response> = None;
    // Eigenschaften eines propstat und dessen Status.
    let mut props: Vec<(Name, Prop)> = Vec::new();
    let mut prop_status: Option<u16> = None;
    let mut prop: Option<(Name, Prop, usize)> = None;
    let mut text_buf = String::new();
    let mut seen_root = false;

    loop {
        let (ns, ev) = r.read_resolved_event().map_err(|_| Error::Protocol)?;
        let ns = match ns {
            ResolveResult::Bound(n) => n.0.to_owned(),
            _ => String::new(),
        };
        let empty = matches!(ev, Event::Empty(_));
        match ev {
            Event::Start(e) | Event::Empty(e) => {
                let local = e.local_name().as_ref().to_owned();
                let name = Name { ns, local };
                if stack.is_empty() {
                    if !name.is(DAV, "multistatus") {
                        return Err(Error::Protocol);
                    }
                    seen_root = true;
                }
                let depth = stack.len();
                if depth >= MAX_DEPTH {
                    return Err(Error::Protocol);
                }
                // Eigenschaft innerhalb von prop: Tiefe merken.
                if let Some((_, p, pd)) = prop.as_mut() {
                    if depth == *pd + 1 {
                        p.children.push(name.clone());
                    }
                    if name.is(CALDAV, "comp")
                        && let Ok(Some(a)) = e.try_get_attribute("name")
                    {
                        p.comps.push(a.value.to_string());
                    }
                } else if stack.last().is_some_and(|p| p.is(DAV, "prop")) && cur.is_some() {
                    prop = Some((name.clone(), Prop::default(), depth));
                } else if name.is(DAV, "response") {
                    if out.len() >= MAX_RESPONSES {
                        return Err(Error::Protocol);
                    }
                    cur = Some(Response::default());
                } else if name.is(DAV, "propstat") {
                    props.clear();
                    prop_status = None;
                }
                text_buf.clear();
                if empty {
                    end_element(
                        &name,
                        depth,
                        &mut cur,
                        &mut out,
                        &mut props,
                        &mut prop_status,
                        &mut prop,
                        &text_buf,
                        &stack,
                    );
                } else {
                    stack.push(name);
                }
            }
            Event::End(_) => {
                let Some(name) = stack.pop() else {
                    return Err(Error::Protocol);
                };
                let depth = stack.len();
                end_element(
                    &name,
                    depth,
                    &mut cur,
                    &mut out,
                    &mut props,
                    &mut prop_status,
                    &mut prop,
                    &text_buf,
                    &stack,
                );
                text_buf.clear();
            }
            Event::Text(t) => {
                let s = t.xml10_content();
                push_text(&mut text_buf, &mut prop, &s);
            }
            Event::CData(t) => {
                let s = t.xml10_content();
                push_text(&mut text_buf, &mut prop, &s);
            }
            Event::GeneralRef(g) => {
                let c = match g.resolve_char_ref() {
                    Ok(Some(c)) => Some(c),
                    _ => entity(&g.xml10_content()),
                };
                let Some(c) = c else {
                    return Err(Error::Protocol);
                };
                push_text(&mut text_buf, &mut prop, c.encode_utf8(&mut [0; 4]));
            }
            Event::DocType(_) => return Err(Error::Protocol),
            Event::Eof => break,
            _ => {}
        }
    }
    if !seen_root || !stack.is_empty() {
        return Err(Error::Protocol);
    }
    Ok(out)
}

fn push_text(buf: &mut String, prop: &mut Option<(Name, Prop, usize)>, s: &str) {
    if buf.len() < 4 * 1024 * 1024 {
        buf.push_str(s);
    }
    if let Some((_, p, _)) = prop.as_mut()
        && p.text.len() < 4 * 1024 * 1024
    {
        p.text.push_str(s);
    }
}

#[allow(clippy::too_many_arguments)]
fn end_element(
    name: &Name,
    depth: usize,
    cur: &mut Option<Response>,
    out: &mut Vec<Response>,
    props: &mut Vec<(Name, Prop)>,
    prop_status: &mut Option<u16>,
    prop: &mut Option<(Name, Prop, usize)>,
    text: &str,
    stack: &[Name],
) {
    if let Some((pn, p, pd)) = prop.as_mut() {
        if name.is(DAV, "href") {
            p.hrefs.push(text.trim().to_owned());
        }
        if depth == *pd && name == pn {
            let (n, p, _) = prop.take().unwrap();
            props.push((n, p));
        }
        return;
    }
    let parent = stack.last();
    if name.is(DAV, "href") && parent.is_some_and(|p| p.is(DAV, "response")) {
        if let Some(c) = cur.as_mut() {
            c.href = text.trim().to_owned();
        }
    } else if name.is(DAV, "status") && parent.is_some_and(|p| p.is(DAV, "propstat")) {
        *prop_status = status_code(text);
    } else if name.is(DAV, "status") && parent.is_some_and(|p| p.is(DAV, "response")) {
        if let Some(c) = cur.as_mut() {
            c.status = status_code(text);
        }
    } else if name.is(DAV, "propstat") {
        if prop_status.is_none_or(|s| (200..300).contains(&s))
            && let Some(c) = cur.as_mut()
        {
            c.props.append(props);
        }
        props.clear();
    } else if name.is(DAV, "response")
        && let Some(c) = cur.take()
    {
        out.push(c);
    }
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// PROPFIND mit den angegebenen Eigenschaften.
pub fn propfind(props: &[(&str, &str)]) -> String {
    let mut s = String::from(
        r#"<?xml version="1.0" encoding="utf-8"?><d:propfind xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav" xmlns:a="urn:ietf:params:xml:ns:carddav" xmlns:cs="http://calendarserver.org/ns/" xmlns:i="http://apple.com/ns/ical/"><d:prop>"#,
    );
    for (ns, local) in props {
        let p = match *ns {
            DAV => "d",
            CALDAV => "c",
            CARDDAV => "a",
            CS => "cs",
            _ => "i",
        };
        s.push_str(&format!("<{p}:{local}/>"));
    }
    s.push_str("</d:prop></d:propfind>");
    s
}

/// `sync-collection` (RFC 6578) ab `token` mit ETags.
pub fn sync_collection(token: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?><d:sync-collection xmlns:d="DAV:"><d:sync-token>{}</d:sync-token><d:sync-level>1</d:sync-level><d:prop><d:getetag/></d:prop></d:sync-collection>"#,
        escape(token)
    )
}

/// Neuer `sync-token` aus einer `sync-collection`-Antwort (Kind von
/// `multistatus`, außerhalb der einzelnen Antworten).
pub fn sync_token(body: &[u8]) -> Result<Option<String>> {
    let text = std::str::from_utf8(body).map_err(|_| Error::Protocol)?;
    let mut r = NsReader::from_str(text);
    let mut depth = 0usize;
    let mut inside = false;
    let mut out = String::new();
    loop {
        let (ns, ev) = r.read_resolved_event().map_err(|_| Error::Protocol)?;
        let is_dav = matches!(&ns, ResolveResult::Bound(n) if n.0 == DAV);
        match ev {
            Event::Start(e) => {
                depth += 1;
                if depth > MAX_DEPTH {
                    return Err(Error::Protocol);
                }
                if depth == 2 && is_dav && e.local_name().as_ref() == "sync-token" {
                    inside = true;
                }
            }
            Event::End(_) => {
                if inside {
                    let t = out.trim().to_owned();
                    return Ok((!t.is_empty()).then_some(t));
                }
                depth = depth.saturating_sub(1);
            }
            Event::Text(t) if inside => out.push_str(&t.xml10_content()),
            Event::CData(t) if inside => out.push_str(&t.xml10_content()),
            Event::GeneralRef(g) if inside => {
                let c = match g.resolve_char_ref() {
                    Ok(Some(c)) => Some(c),
                    _ => entity(&g.xml10_content()),
                };
                out.push(c.ok_or(Error::Protocol)?);
            }
            Event::Eof => return Ok(None),
            _ => {}
        }
        if out.len() > 1024 {
            return Err(Error::Protocol);
        }
    }
}

/// `calendar-multiget` bzw. `addressbook-multiget` für die angegebenen Pfade.
pub fn multiget(calendar: bool, hrefs: &[String]) -> String {
    let (root, data) = if calendar {
        ("c:calendar-multiget", "c:calendar-data")
    } else {
        ("a:addressbook-multiget", "a:address-data")
    };
    let mut s = format!(
        r#"<?xml version="1.0" encoding="utf-8"?><{root} xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav" xmlns:a="urn:ietf:params:xml:ns:carddav"><d:prop><d:getetag/><{data}/></d:prop>"#
    );
    for h in hrefs {
        s.push_str(&format!("<d:href>{}</d:href>", escape(h)));
    }
    s.push_str(&format!("</{root}>"));
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multistatus_lesen() {
        let body = br#"<?xml version="1.0"?>
<D:multistatus xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav" xmlns:CS="http://calendarserver.org/ns/">
 <D:response>
  <D:href>/cal/alice/work/</D:href>
  <D:propstat>
   <D:prop>
    <D:resourcetype><D:collection/><C:calendar/></D:resourcetype>
    <D:displayname>Arbeit &amp; Termine</D:displayname>
    <CS:getctag>42</CS:getctag>
    <C:supported-calendar-component-set><C:comp name="VEVENT"/><C:comp name="VTODO"/></C:supported-calendar-component-set>
   </D:prop>
   <D:status>HTTP/1.1 200 OK</D:status>
  </D:propstat>
  <D:propstat>
   <D:prop><D:getetag/></D:prop>
   <D:status>HTTP/1.1 404 Not Found</D:status>
  </D:propstat>
 </D:response>
 <D:response>
  <D:href>/cal/alice/work/a.ics</D:href>
  <D:propstat><D:prop><D:getetag>"e1"</D:getetag><C:calendar-data><![CDATA[BEGIN:VCALENDAR
END:VCALENDAR]]></C:calendar-data></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat>
 </D:response>
 <D:response><D:href>/cal/alice/work/weg.ics</D:href><D:status>HTTP/1.1 404 Not Found</D:status></D:response>
</D:multistatus>"#;
        let r = multistatus(body).unwrap();
        assert_eq!(r.len(), 3);
        assert_eq!(r[0].href, "/cal/alice/work/");
        assert!(r[0].has_type(CALDAV, "calendar"));
        assert_eq!(
            r[0].text(DAV, "displayname").as_deref(),
            Some("Arbeit & Termine")
        );
        assert_eq!(r[0].text(CS, "getctag").as_deref(), Some("42"));
        assert_eq!(
            r[0].prop(CALDAV, "supported-calendar-component-set")
                .unwrap()
                .comps,
            ["VEVENT", "VTODO"]
        );
        // Eigenschaft mit 404 wird nicht übernommen.
        assert!(r[0].prop(DAV, "getetag").is_none());
        assert_eq!(r[1].text(DAV, "getetag").as_deref(), Some("\"e1\""));
        assert!(
            r[1].text(CALDAV, "calendar-data")
                .unwrap()
                .starts_with("BEGIN:VCALENDAR")
        );
        assert_eq!(r[2].status, Some(404));
    }

    #[test]
    fn href_in_eigenschaft() {
        let body = br#"<multistatus xmlns="DAV:"><response><href>/</href><propstat><prop><current-user-principal><href>/principals/alice/</href></current-user-principal></prop><status>HTTP/1.1 200 OK</status></propstat></response></multistatus>"#;
        let r = multistatus(body).unwrap();
        assert_eq!(
            r[0].prop(DAV, "current-user-principal").unwrap().hrefs,
            ["/principals/alice/"]
        );
        assert_eq!(r[0].href, "/");
    }

    #[test]
    fn ungueltiges_xml_und_entitaeten() {
        // DTD und eigene Entitäten (XXE, Entitätenbombe) werden abgewiesen.
        let xxe = br#"<?xml version="1.0"?><!DOCTYPE m [<!ENTITY x SYSTEM "file:///etc/passwd">]><multistatus xmlns="DAV:"><response><href>&x;</href></response></multistatus>"#;
        assert!(multistatus(xxe).is_err());
        let unbekannt =
            br#"<multistatus xmlns="DAV:"><response><href>&x;</href></response></multistatus>"#;
        assert!(multistatus(unbekannt).is_err());
        assert!(multistatus(b"<html>Fehler</html>").is_err());
        assert!(multistatus(b"<multistatus xmlns=\"DAV:\"><response>").is_err());
        assert!(multistatus(&[0xff, 0xfe]).is_err());
        let tief = format!(
            "<multistatus xmlns=\"DAV:\">{}{}</multistatus>",
            "<x>".repeat(100),
            "</x>".repeat(100)
        );
        assert!(multistatus(tief.as_bytes()).is_err());
    }

    #[test]
    fn anfragen_maskieren_pfade() {
        let s = multiget(true, &["/a/<b>&\".ics".into()]);
        assert!(s.contains("<d:href>/a/&lt;b&gt;&amp;&quot;.ics</d:href>"));
    }
}
