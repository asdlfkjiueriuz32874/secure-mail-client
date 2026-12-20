//! Abgeschottete HTML-Ansicht empfangener Nachrichten (Konzept Abschn. 7
//! „Anzeige“, Stufe 2).
//!
//! Vertrauensgrenze: Das HTML stammt vom Absender. Es wird im Kern nach einer
//! Allowlist bereinigt (`ammonia`, html5ever) und erst danach in einer
//! getrennten Ansicht ohne Skripte, Formulare, Navigation und Netz gezeigt.
//!
//! - Keine Skripte, Formulare, Rahmen, `<style>`-Blöcke, Klassen, IDs oder
//!   Ereignisattribute; Inline-Stile nur ohne `url(`, `@import`, Escapes
//!   und feste Positionierung.
//! - Links sind im Dokument nicht anklickbar: Aus `<a>` wird ein markierter
//!   Text mit Nummer. Ziele stehen außerhalb des Inhalts in einer Liste und
//!   werden erst nach Anzeige und Nutzeraktion geöffnet.
//! - Bilder: eingebettete (`cid:`) aus der Nachricht selbst; fremde nur auf
//!   ausdrücklichen Wunsch, dann lädt der Kern sie (nur HTTPS, Grenzen für
//!   Anzahl, Größe und Zeit, Format anhand der Dateisignatur) und bettet sie
//!   als `data:`-Adresse ein. Das Dokument selbst lädt nie etwas.
//! - Platzhalter für Bilder und Links tragen eine Zufallskennung je
//!   Darstellung, damit Text aus der Nachricht sie nicht nachahmen kann.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use serde::Serialize;

use crate::error::{Error, Result};
use crate::tls::{self, Trust};

/// Höchstzahl Bilder je Nachricht (eingebettet und fremd).
pub const MAX_IMAGES: usize = 50;
/// Höchstgröße eines Bildes.
pub const MAX_IMAGE: usize = 5 * 1024 * 1024;
/// Höchstgröße aller Bilder einer Nachricht zusammen.
pub const MAX_IMAGES_TOTAL: usize = 15 * 1024 * 1024;
/// Höchstzahl Links je Nachricht.
pub const MAX_LINKS: usize = 500;
const MAX_URL: usize = 2048;
const MAX_STYLE: usize = 2000;
const FETCH_TIMEOUT: Duration = Duration::from_secs(10);
/// Leeres, durchsichtiges GIF (1 × 1) für nicht geladene Bilder.
const BLANK_GIF: &str =
    "data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7";

/// Content-Security-Policy der Ansicht (Antwortkopf des Protokolls).
pub const CSP: &str = "default-src 'none'; img-src data:; style-src 'unsafe-inline'; \
                       base-uri 'none'; form-action 'none'; sandbox";

const TAGS: &[&str] = &[
    "a",
    "abbr",
    "b",
    "big",
    "blockquote",
    "br",
    "caption",
    "center",
    "cite",
    "code",
    "col",
    "colgroup",
    "dd",
    "del",
    "div",
    "dl",
    "dt",
    "em",
    "font",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "hr",
    "i",
    "img",
    "ins",
    "kbd",
    "li",
    "mark",
    "ol",
    "p",
    "pre",
    "q",
    "s",
    "small",
    "span",
    "strike",
    "strong",
    "sub",
    "sup",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "tr",
    "tt",
    "u",
    "ul",
];

const GENERIC_ATTRS: &[&str] = &[
    "align", "bgcolor", "border", "color", "dir", "height", "lang", "style", "title", "valign",
    "width",
];

/// Ein Link aus der Nachricht. Das Ziel zeigt die Oberfläche vor dem Öffnen.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Link {
    /// Nummer im Dokument (ab 1).
    pub number: usize,
    pub href: String,
    /// Sichtbarer Linktext (gekürzt).
    pub text: String,
    /// `mailto:`-Link: Adresse für das Schreibfenster.
    pub mail: Option<String>,
}

/// Bild im Dokument.
#[derive(Clone, Debug)]
enum ImageRef {
    Cid(String),
    Remote(String),
    Invalid,
}

/// Bereinigtes Dokument mit Platzhaltern, vor dem Einsetzen der Bilder.
pub struct Prepared {
    body: String,
    nonce: String,
    images: Vec<ImageRef>,
    cids: HashMap<String, Vec<u8>>,
    links: Vec<Link>,
}

/// Fertige Ansicht.
pub struct Rendered {
    pub html: String,
    pub links: Vec<Link>,
    /// Fremde Bilder im Dokument (geladen oder nicht).
    pub remote_images: usize,
    /// Davon tatsächlich geladen.
    pub loaded_images: usize,
}

/// Geprüftes Bild (Format aus der Dateisignatur).
#[derive(Clone)]
pub struct Image {
    mime: &'static str,
    data: Vec<u8>,
}

impl Image {
    /// Nur PNG, JPEG, GIF und WebP; kein SVG.
    pub fn check(data: Vec<u8>) -> Option<Image> {
        if data.len() > MAX_IMAGE {
            return None;
        }
        let mime = if data.starts_with(b"\x89PNG\r\n\x1a\n") {
            "image/png"
        } else if data.starts_with(b"\xff\xd8\xff") {
            "image/jpeg"
        } else if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
            "image/gif"
        } else if data.len() > 12 && &data[..4] == b"RIFF" && &data[8..12] == b"WEBP" {
            "image/webp"
        } else {
            return None;
        };
        Some(Image { mime, data })
    }

    fn data_url(&self) -> String {
        format!(
            "data:{};base64,{}",
            self.mime,
            base64::engine::general_purpose::STANDARD.encode(&self.data)
        )
    }
}

impl Prepared {
    /// Adressen der fremden Bilder (ohne Doppelte, höchstens [`MAX_IMAGES`]).
    pub fn remote_urls(&self) -> Vec<String> {
        let mut seen = HashSet::new();
        self.images
            .iter()
            .filter_map(|i| match i {
                ImageRef::Remote(u) if seen.insert(u.clone()) => Some(u.clone()),
                _ => None,
            })
            .take(MAX_IMAGES)
            .collect()
    }
}

fn nonce() -> Result<String> {
    let b = tresor::kdf::random_bytes::<12>().map_err(|_| Error::Encryption)?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

/// Stil-Attribut nur ohne Nachladen, Escapes und feste Positionierung.
fn safe_style(v: &str) -> bool {
    let l = v.to_ascii_lowercase();
    v.len() <= MAX_STYLE
        && ![
            "url(",
            "image(",
            "image-set",
            "expression",
            "import",
            "\\",
            "javascript",
            "behavior",
            "binding",
            "fixed",
            "sticky",
        ]
        .iter()
        .any(|bad| l.contains(bad))
}

/// Geprüftes Linkziel und ggf. Mailadresse.
type Target = (String, Option<String>);

fn link_target(href: &str) -> Option<Target> {
    if href.len() > MAX_URL {
        return None;
    }
    let u = url::Url::parse(href.trim()).ok()?;
    match u.scheme() {
        "http" | "https" if u.host_str().is_some() => Some((u.to_string(), None)),
        "mailto" => {
            let addr = u.path().split(',').next().unwrap_or("").to_owned();
            let addr = percent_decode(&addr);
            (addr.contains('@') && addr.len() <= 254 && !addr.chars().any(char::is_control))
                .then(|| (u.to_string(), Some(addr)))
        }
        _ => None,
    }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Some(hex) = s.get(i + 1..i + 3)
            && let Ok(v) = u8::from_str_radix(hex, 16)
        {
            out.push(v);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Bereitet die HTML-Fassung einer (ggf. entschlüsselten) Nachricht vor.
/// `Ok(None)`: keine HTML-Fassung.
pub fn prepare(raw: &[u8]) -> Result<Option<Prepared>> {
    let Some(src) = crate::mime::html_source(raw)? else {
        return Ok(None);
    };
    prepare_source(src).map(Some)
}

/// Bereinigt ein HTML-Bruchstück (z. B. die HTML-Notiz eines Termins, #173)
/// mit denselben Regeln wie Mails: Allowlist, Links nummeriert und nicht
/// anklickbar, keine eingebetteten Teile, fremde Bilder nie geladen.
/// Höchstens [`crate::mime::MAX_TEXT`].
pub fn render_fragment(html: &str) -> Result<Rendered> {
    if html.len() > crate::mime::MAX_TEXT {
        return Err(Error::MessageTooLarge);
    }
    let p = prepare_source(crate::mime::HtmlSource {
        html: html.to_owned(),
        cids: HashMap::new(),
    })?;
    Ok(finish_with(p, &HashMap::new(), EVENT_CSS))
}

/// Zusätzliche Regeln für Termine (#173): nie waagrecht scrollen.
const EVENT_CSS: &str = "html,body{overflow-x:hidden}body{margin:12px 16px}\
     pre,.smc-text{white-space:pre-wrap}\
     table{width:auto!important;max-width:100%}td,th{word-break:break-word}";

/// Fertiges Dokument aus bereits bereinigtem und nummeriertem Inhalt (vom
/// Kern erzeugt, z. B. aus Text). Für Termine (#173).
pub fn event_document(body: &str) -> String {
    document_with(body, EVENT_CSS)
}

fn prepare_source(src: crate::mime::HtmlSource) -> Result<Prepared> {
    let nonce = nonce()?;
    let img_tag = format!("smc-img-{nonce}");
    let link_tag = format!("smc-link-{nonce}");
    let images: Arc<Mutex<Vec<ImageRef>>> = Arc::default();
    let hrefs: Arc<Mutex<Vec<Target>>> = Arc::default();

    let mut tag_attrs: HashMap<&str, HashSet<&str>> = HashMap::new();
    tag_attrs.insert("a", ["href"].into());
    tag_attrs.insert("img", ["src", "alt"].into());
    tag_attrs.insert("td", ["colspan", "rowspan", "nowrap"].into());
    tag_attrs.insert("th", ["colspan", "rowspan", "nowrap"].into());
    tag_attrs.insert("table", ["cellpadding", "cellspacing", "summary"].into());
    tag_attrs.insert("font", ["face", "size"].into());
    tag_attrs.insert("ol", ["start", "type"].into());
    tag_attrs.insert("ul", ["type"].into());
    tag_attrs.insert("col", ["span"].into());
    tag_attrs.insert("colgroup", ["span"].into());

    let body = {
        let img_tag = img_tag.clone();
        let link_tag = link_tag.clone();
        let images = Arc::clone(&images);
        let hrefs = Arc::clone(&hrefs);
        ammonia::Builder::default()
            .tags(TAGS.iter().copied().collect())
            .clean_content_tags(["script", "style", "template", "noscript", "title", "head"].into())
            .generic_attributes(GENERIC_ATTRS.iter().copied().collect())
            .tag_attributes(tag_attrs)
            .url_schemes(["http", "https", "mailto", "cid"].into())
            .url_relative(ammonia::UrlRelative::Deny)
            .link_rel(None)
            .strip_comments(true)
            .attribute_filter(move |element, attribute, value| {
                // Spitze Klammern in Attributwerten entfernen: im Ergebnis
                // steht „<“ dann nur noch am Anfang eines Elements.
                let value: String = value.chars().filter(|c| *c != '<' && *c != '>').collect();
                match (element, attribute) {
                    (_, "style") => safe_style(&value).then_some(value.into()),
                    ("img", "src") => {
                        let mut imgs = images.lock().unwrap_or_else(|e| e.into_inner());
                        if imgs.len() >= MAX_IMAGES {
                            return None;
                        }
                        let r = if let Some(cid) = value.strip_prefix("cid:") {
                            ImageRef::Cid(percent_decode(cid))
                        } else if value.len() <= MAX_URL
                            && url::Url::parse(&value).is_ok_and(|u| u.scheme() == "https")
                        {
                            ImageRef::Remote(value.clone())
                        } else {
                            ImageRef::Invalid
                        };
                        imgs.push(r);
                        Some(format!("{img_tag}:{}", imgs.len() - 1).into())
                    }
                    ("a", "href") => {
                        let mut h = hrefs.lock().unwrap_or_else(|e| e.into_inner());
                        let t = link_target(&value)?;
                        if h.len() >= MAX_LINKS {
                            return None;
                        }
                        h.push(t);
                        Some(format!("{link_tag}:{}", h.len()).into())
                    }
                    _ => Some(value.into()),
                }
            })
            .clean(&src.html)
            .to_string()
    };

    // Links: <a …>…</a> → markierter Text mit Nummer (nicht anklickbar).
    // html5ever kann <a> verschachteln (z. B. über Tabellen), daher mit
    // Stapel: jedes Start- und End-Element wird einzeln ersetzt.
    let hrefs = std::mem::take(&mut *hrefs.lock().unwrap_or_else(|e| e.into_inner()));
    let mut out = String::with_capacity(body.len());
    let mut links = Vec::new();
    // Offene Links: (Nummer, Anfang des Inhalts in `body`).
    let mut stack: Vec<(Option<usize>, usize)> = Vec::new();
    let mut pos = 0;
    while let Some((at, kind)) = next_anchor(&body[pos..]) {
        let at = pos + at;
        out.push_str(&body[pos..at]);
        match kind {
            Anchor::Open => {
                let Some(end) = body[at..].find('>') else {
                    pos = body.len();
                    break;
                };
                let start_tag = &body[at..=at + end];
                let number = start_tag
                    .find(&format!("\"{link_tag}:"))
                    .and_then(|i| {
                        let n = &start_tag[i + link_tag.len() + 2..];
                        n[..n.find('"')?].parse::<usize>().ok()
                    })
                    .filter(|n| *n >= 1 && *n <= hrefs.len());
                out.push_str(if number.is_some() {
                    "<span class=\"smc-link\">"
                } else {
                    "<span>"
                });
                pos = at + end + 1;
                stack.push((number, pos));
            }
            Anchor::Close => {
                match stack.pop() {
                    Some((Some(n), from)) => {
                        let (href, mail) = hrefs[n - 1].clone();
                        let mut text: String = crate::html::to_text(&body[from..at])
                            .split_whitespace()
                            .collect::<Vec<_>>()
                            .join(" ");
                        if text.chars().count() > 200 {
                            text = text.chars().take(200).collect::<String>() + "…";
                        }
                        links.push(Link {
                            number: n,
                            href,
                            text,
                            mail,
                        });
                        out.push_str(&format!("<sup class=\"smc-ref\">[{n}]</sup></span>"));
                    }
                    Some((None, _)) => out.push_str("</span>"),
                    // Unpassendes Ende: weglassen.
                    None => {}
                }
                pos = at + 4;
            }
        }
    }
    out.push_str(&body[pos..]);
    for _ in stack {
        out.push_str("</span>");
    }
    links.sort_by_key(|l| l.number);

    Ok(Prepared {
        body: out,
        nonce,
        images: std::mem::take(&mut *images.lock().unwrap_or_else(|e| e.into_inner())),
        cids: src.cids,
        links,
    })
}

enum Anchor {
    Open,
    Close,
}

/// Nächstes `<a …>`/`<a>` oder `</a>` im bereinigten HTML. „<“ steht dort
/// nur am Anfang eines Elements (Text ist maskiert, Attributwerte ohne „<“).
fn next_anchor(s: &str) -> Option<(usize, Anchor)> {
    let mut from = 0;
    while let Some(i) = s[from..].find('<') {
        let at = from + i;
        let rest = &s.as_bytes()[at + 1..];
        if rest.starts_with(b"/a>") {
            return Some((at, Anchor::Close));
        }
        if rest.first() == Some(&b'a') && matches!(rest.get(1), Some(b' ') | Some(b'>')) {
            return Some((at, Anchor::Open));
        }
        from = at + 1;
    }
    None
}

/// Setzt Bilder ein und baut das vollständige Dokument. Fremde Bilder nur,
/// wenn sie in `fetched` stehen (also auf Wunsch geladen wurden).
pub fn finish(p: Prepared, fetched: &HashMap<String, Image>) -> Rendered {
    finish_with(p, fetched, "")
}

fn finish_with(p: Prepared, fetched: &HashMap<String, Image>, extra_css: &str) -> Rendered {
    let mut html = p.body;
    let mut total = 0usize;
    let mut remote = 0usize;
    let mut loaded = 0usize;
    let mut cid_cache: HashMap<String, Option<Image>> = HashMap::new();
    for (i, r) in p.images.iter().enumerate() {
        let placeholder = format!("\"smc-img-{}:{i}\"", p.nonce);
        let img = match r {
            ImageRef::Cid(id) => cid_cache
                .entry(id.clone())
                .or_insert_with(|| p.cids.get(id).and_then(|d| Image::check(d.clone())))
                .clone(),
            ImageRef::Remote(u) => {
                remote += 1;
                let f = fetched.get(u).cloned();
                if f.is_some() {
                    loaded += 1;
                }
                f
            }
            ImageRef::Invalid => None,
        };
        let src = match img {
            Some(img) if total + img.data.len() <= MAX_IMAGES_TOTAL => {
                total += img.data.len();
                img.data_url()
            }
            _ => BLANK_GIF.to_owned(),
        };
        html = html.replace(&placeholder, &format!("\"{src}\""));
    }
    Rendered {
        html: document_with(&html, extra_css),
        links: p.links,
        remote_images: remote,
        loaded_images: loaded,
    }
}

/// Umrahmendes Dokument. Feste Farben sind hier gewollt: Mails sind für
/// hellen Hintergrund gestaltet und werden unabhängig vom Erscheinungsbild
/// der App auf Weiß gezeigt (dokumentierte Ausnahme der Design-Vorgaben).
fn document_with(body: &str, extra_css: &str) -> String {
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\">\
         <meta name=\"color-scheme\" content=\"light\">\
         <meta name=\"referrer\" content=\"no-referrer\">\
         <style>\
         html{{background:#fff;color:#1d1d1f}}\
         body{{margin:16px;font:14px/1.5 -apple-system,BlinkMacSystemFont,\"Segoe UI\",system-ui,sans-serif;overflow-wrap:anywhere}}\
         img{{max-width:100%;height:auto}}\
         table{{max-width:100%}}\
         .smc-link{{color:#0a64d8;text-decoration:underline}}\
         .smc-ref{{color:#6e6e73;font-size:11px;margin-left:1px;text-decoration:none}}\
         blockquote{{margin:0 0 0 8px;padding-left:12px;border-left:3px solid #d2d2d7;color:#3a3a3c}}\
         {extra_css}</style></head><body>{body}</body></html>"
    )
}

/// Lädt fremde Bilder auf ausdrücklichen Wunsch: nur HTTPS (auch bei
/// Weiterleitungen), höchstens drei Weiterleitungen, 10 s je Bild,
/// [`MAX_IMAGE`] je Bild und [`MAX_IMAGES_TOTAL`] insgesamt, ohne Cookies
/// und ohne Referer. Fehler einzelner Bilder werden übergangen.
pub async fn fetch_images(trust: &Trust, urls: &[String]) -> Result<HashMap<String, Image>> {
    let tls = tls::client_config(trust)?;
    let client = crate::relay::http_builder(reqwest::Client::builder())?
        .tls_backend_preconfigured((*tls).clone())
        .https_only(true)
        .redirect(reqwest::redirect::Policy::limited(3))
        .referer(false)
        .timeout(FETCH_TIMEOUT)
        .build()
        .map_err(|_| Error::Tls)?;
    let mut out = HashMap::new();
    let mut total = 0usize;
    for u in urls.iter().take(MAX_IMAGES) {
        if total >= MAX_IMAGES_TOTAL {
            break;
        }
        let Ok(mut resp) = client.get(u).send().await else {
            continue;
        };
        if !resp.status().is_success() {
            continue;
        }
        let mut body = Vec::new();
        let mut ok = true;
        loop {
            match resp.chunk().await {
                Ok(Some(c)) => {
                    if body.len() + c.len() > MAX_IMAGE
                        || total + body.len() + c.len() > MAX_IMAGES_TOTAL
                    {
                        ok = false;
                        break;
                    }
                    body.extend_from_slice(&c);
                }
                Ok(None) => break,
                Err(_) => {
                    ok = false;
                    break;
                }
            }
        }
        if !ok {
            continue;
        }
        if let Some(img) = Image::check(body) {
            total += img.data.len();
            out.insert(u.clone(), img);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

    fn render(html: &str) -> Rendered {
        let raw = format!(
            "From: a@example.org\r\nSubject: H\r\nMIME-Version: 1.0\r\nContent-Type: text/html; charset=utf-8\r\n\r\n{html}\r\n"
        );
        finish(prepare(raw.as_bytes()).unwrap().unwrap(), &HashMap::new())
    }

    #[test]
    fn skripte_formulare_rahmen_entfernt() {
        let r = render(
            "<p onclick=\"x()\">Hallo</p><script>alert(1)</script><form action=\"https://evil.example.org\"><input name=p></form>\
             <iframe src=\"https://evil.example.org\"></iframe><style>body{background:url(https://t.example.org)}</style>\
             <meta http-equiv=refresh content=\"0;url=https://evil.example.org\"><base href=\"https://evil.example.org/\">\
             <object data=x></object><svg><script>1</script></svg><link rel=stylesheet href=https://t.example.org/a.css>",
        );
        let h = r.html.to_lowercase();
        for bad in [
            "<script",
            "onclick",
            "<form",
            "<input",
            "<iframe",
            "<object",
            "<svg",
            "<link",
            "<base",
            "http-equiv",
            "evil.example.org",
            "t.example.org",
        ] {
            assert!(!h.contains(bad), "{bad} entfernt");
        }
        assert!(h.contains("hallo"));
    }

    #[test]
    fn stile_ohne_nachladen() {
        let r = render(
            "<p style=\"color:red\">a</p><p style=\"background:url(https://t.example.org/p.gif)\">b</p>\
             <p style=\"background:u\\72l(https://t.example.org)\">c</p><div style=\"position:fixed;top:0\">d</div>",
        );
        assert!(r.html.contains("style=\"color:red\""));
        assert!(!r.html.contains("t.example.org"));
        assert!(!r.html.contains("fixed"));
    }

    #[test]
    fn links_nicht_anklickbar_mit_liste() {
        let r = render(
            "<p>Siehe <a href=\"https://example.org/angebot?id=1\" title=\"x\">Angebot <b>hier</b></a> und \
             <a href=\"mailto:bob%40example.org?subject=Hi\">Bob</a>, <a href=\"javascript:alert(1)\">böse</a>, \
             <a href=\"file:///etc/passwd\">lokal</a>, <a href=\"/relativ\">rel</a></p>",
        );
        assert!(!r.html.contains("<a"), "kein Link-Element");
        assert!(!r.html.contains("href"));
        assert!(!r.html.contains("javascript"));
        assert!(!r.html.contains("/etc/passwd"));
        assert_eq!(r.links.len(), 2);
        assert_eq!(r.links[0].number, 1);
        assert_eq!(r.links[0].href, "https://example.org/angebot?id=1");
        assert_eq!(r.links[0].text, "Angebot hier");
        assert_eq!(r.links[1].mail.as_deref(), Some("bob@example.org"));
        assert!(r.html.contains(
            "<span class=\"smc-link\">Angebot <b>hier</b><sup class=\"smc-ref\">[1]</sup></span>"
        ));
        assert!(r.html.contains("böse"), "Text bleibt");
    }

    #[test]
    fn verschachtelte_links_ueber_tabellen() {
        // Regression (Robustheitstest): html5ever kann <a> über Tabellen
        // verschachteln; kein <a> darf übrig bleiben.
        let r = render(
            "<a href=\"https://example.org/1\">eins<table><tr><td>x<a href=\"https://example.org/2\">zwei</td></tr></table>",
        );
        assert!(!r.html.contains("<a"), "{}", r.html);
        assert!(!r.html.contains("href"));
        assert_eq!(
            r.links.iter().map(|l| l.number).collect::<Vec<_>>(),
            vec![1, 2]
        );
        assert_eq!(
            r.html.matches("<span").count(),
            r.html.matches("</span>").count()
        );
    }

    #[test]
    fn platzhalter_nicht_nachahmbar() {
        // Text, der wie ein Platzhalter aussieht, bleibt Text.
        let r = render(
            "<p>&lt;a href=\"smc-link-0:1\"&gt; src=\"smc-img-0:0\"</p><img src=\"smc-img-0:0\">",
        );
        assert!(r.links.is_empty());
        assert!(!r.html.contains("<a"));
        assert!(!r.html.contains("<img src=\"smc-img"));
        // Spitze Klammern in Attributen werden entfernt.
        let r = render("<span title=\"<a href=x>\">t</span>");
        assert!(!r.html.contains("title=\"<"));
    }

    #[test]
    fn fremde_bilder_nur_auf_wunsch() {
        let raw = "From: a@example.org\r\nSubject: H\r\nContent-Type: text/html\r\n\r\n\
                   <img src=\"https://t.example.org/p.png\" width=1 height=1><img src=\"http://t.example.org/q.png\">\
                   <img src=\"https://t.example.org/p.png\"><img src=\"data:image/png;base64,AAAA\">\r\n";
        let p = prepare(raw.as_bytes()).unwrap().unwrap();
        assert_eq!(
            p.remote_urls(),
            vec!["https://t.example.org/p.png".to_string()],
            "nur HTTPS, ohne Doppelte"
        );
        let ohne = finish(prepare(raw.as_bytes()).unwrap().unwrap(), &HashMap::new());
        assert!(!ohne.html.contains("t.example.org"));
        assert_eq!(ohne.remote_images, 2);
        assert_eq!(ohne.loaded_images, 0);
        let mut f = HashMap::new();
        f.insert(
            "https://t.example.org/p.png".to_string(),
            Image::check(PNG.to_vec()).unwrap(),
        );
        let mit = finish(p, &f);
        assert_eq!(mit.loaded_images, 2);
        assert!(mit.html.contains("src=\"data:image/png;base64,"));
        assert!(!mit.html.contains("t.example.org"));
    }

    #[test]
    fn eingebettete_bilder_aus_der_nachricht() {
        let raw = b"From: a@example.org\r\nSubject: H\r\nMIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=\"r\"\r\n\r\n\
--r\r\nContent-Type: text/html\r\n\r\n<p><img src=\"cid:logo@example.org\"><img src=\"cid:fehlt@example.org\"><img src=\"cid:svg@example.org\"></p>\r\n\
--r\r\nContent-Type: image/png\r\nContent-ID: <logo@example.org>\r\nContent-Transfer-Encoding: base64\r\n\r\niVBORw0KGgoAAAANSUhEUg==\r\n\
--r\r\nContent-Type: image/svg+xml\r\nContent-ID: <svg@example.org>\r\n\r\n<svg xmlns=\"http://www.w3.org/2000/svg\"><script>1</script></svg>\r\n--r--\r\n";
        let r = finish(prepare(raw).unwrap().unwrap(), &HashMap::new());
        assert_eq!(r.html.matches("data:image/png;base64,").count(), 1);
        assert_eq!(
            r.html.matches(BLANK_GIF).count(),
            2,
            "fehlend und SVG: Platzhalter"
        );
        assert!(!r.html.contains("svg+xml"));
        assert_eq!(r.remote_images, 0);
    }

    #[test]
    fn bildformat_aus_signatur() {
        assert!(Image::check(PNG.to_vec()).is_some());
        assert!(Image::check(b"GIF89a....".to_vec()).is_some());
        assert!(Image::check(b"<svg></svg>".to_vec()).is_none());
        assert!(Image::check(b"<html>".to_vec()).is_none());
        let mut gross = PNG.to_vec();
        gross.resize(MAX_IMAGE + 1, 0);
        assert!(Image::check(gross).is_none());
    }

    #[test]
    fn ohne_html_keine_ansicht() {
        let raw = b"From: a@example.org\r\nSubject: T\r\nContent-Type: text/plain\r\n\r\nText\r\n";
        assert!(prepare(raw).unwrap().is_none());
    }
}
