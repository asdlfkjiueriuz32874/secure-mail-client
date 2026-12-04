//! HTML für ausgehende Nachrichten (Etappe 11, WYSIWYG-Editor).
//!
//! Vertrauensgrenze: Das HTML kommt aus der Oberfläche (Editor) und kann
//! eingefügte fremde Inhalte enthalten. Verbindlich bereinigt wird hier im
//! Kern mit einer Allowlist (`ammonia`, html5ever): nur Textauszeichnung,
//! Listen, Überschriften, Zitate und Links (`http`, `https`, `mailto`).
//! Keine Skripte, Formulare, Bilder, Stile, Klassen oder Ereignisattribute;
//! keine relativen oder lokalen Adressen. Die Textfassung für
//! `multipart/alternative` entsteht aus dem bereinigten HTML, nicht aus
//! einer zweiten Eingabe der Oberfläche, damit beide Fassungen denselben
//! Inhalt zeigen.

use std::collections::HashSet;

use crate::error::{Error, Result};
use crate::send::MAX_BODY;

/// Erlaubte Elemente.
const TAGS: &[&str] = &[
    "p",
    "br",
    "strong",
    "b",
    "em",
    "i",
    "u",
    "s",
    "ul",
    "ol",
    "li",
    "h1",
    "h2",
    "h3",
    "blockquote",
    "a",
    "code",
    "pre",
    "hr",
];

/// Bereinigt HTML aus dem Editor nach der Allowlist.
pub fn sanitize(html: &str) -> Result<String> {
    if html.len() > MAX_BODY {
        return Err(Error::InvalidInput("Text ist zu lang"));
    }
    let tags: HashSet<&str> = TAGS.iter().copied().collect();
    let clean = ammonia::Builder::default()
        .tags(tags)
        .clean_content_tags(["script", "style", "template", "noscript"].into())
        .generic_attributes(HashSet::new())
        .tag_attributes(
            [("a", ["href"].into()), ("ol", ["start"].into())]
                .into_iter()
                .collect(),
        )
        .url_schemes(["http", "https", "mailto"].into())
        .url_relative(ammonia::UrlRelative::Deny)
        .link_rel(Some("noopener noreferrer"))
        .strip_comments(true)
        .clean(html)
        .to_string();
    Ok(clean)
}

/// Dokument für den `text/html`-Teil: bereinigter Inhalt in einem schlichten
/// Rahmen (Zeichensatz, keine externen Ressourcen).
pub fn document(clean_body: &str) -> String {
    format!(
        "<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\"></head><body>\n{clean_body}\n</body></html>\n"
    )
}

// ---------------------------------------------------------------------------
// Textfassung

fn entity(name: &str) -> Option<char> {
    match name {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some('\u{a0}'),
        n if n.starts_with("#x") || n.starts_with("#X") => u32::from_str_radix(&n[2..], 16)
            .ok()
            .and_then(char::from_u32),
        n if n.starts_with('#') => n[1..].parse().ok().and_then(char::from_u32),
        _ => None,
    }
}

fn decode(s: &str, out: &mut String) {
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let tail = &rest[i + 1..];
        match tail.find(';').filter(|&j| j <= 10) {
            Some(j) if entity(&tail[..j]).is_some() => {
                out.push(entity(&tail[..j]).unwrap_or('&'));
                rest = &tail[j + 1..];
            }
            _ => {
                out.push('&');
                rest = tail;
            }
        }
    }
    out.push_str(rest);
}

/// Liste mit Zähler (`None`: Aufzählung).
struct List {
    next: Option<u64>,
}

/// Textfassung aus bereinigtem HTML (Ausgabe von [`sanitize`]): Absätze durch
/// Leerzeilen, Listen mit „- “ bzw. „1. “, Zitate mit „> “, Links als
/// „Text <Adresse>“, wenn sich beide unterscheiden.
pub fn to_text(clean: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut quote = 0usize;
    let mut lists: Vec<List> = Vec::new();
    let mut href: Option<(String, usize)> = None;
    let mut pre = false;

    fn flush(lines: &mut Vec<String>, cur: &mut String, quote: usize) {
        let text = std::mem::take(cur);
        let prefix = "> ".repeat(quote);
        for l in text.split('\n') {
            let l = l.trim_end();
            lines.push(format!("{prefix}{l}").trim_end().to_owned());
        }
    }
    /// Leerzeile auf Zitatebene `quote`. Folgt sie auf eine Leerzeile, wird
    /// nur beim Verlassen eines Zitats die Ebene der Leerzeile verringert.
    fn blank(lines: &mut Vec<String>, quote: usize) {
        let p = "> ".repeat(quote).trim_end().to_owned();
        match lines.last_mut() {
            None => {}
            Some(l) if l.trim_start_matches(['>', ' ']).is_empty() => {
                if p.len() < l.len() {
                    *l = p;
                }
            }
            Some(_) => lines.push(p),
        }
    }

    let mut rest = clean;
    while !rest.is_empty() {
        let Some(lt) = rest.find('<') else {
            push_text(&mut cur, rest, pre);
            break;
        };
        push_text(&mut cur, &rest[..lt], pre);
        let Some(gt) = rest[lt..].find('>') else {
            break;
        };
        let tag = &rest[lt + 1..lt + gt];
        rest = &rest[lt + gt + 1..];
        let closing = tag.starts_with('/');
        let name: String = tag
            .trim_start_matches('/')
            .split(|c: char| c.is_whitespace() || c == '/')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        let block = matches!(
            name.as_str(),
            "p" | "h1" | "h2" | "h3" | "pre" | "ul" | "ol" | "blockquote" | "hr"
        );
        match (name.as_str(), closing) {
            ("br", _) => cur.push('\n'),
            ("li", false) => {
                if !cur.trim().is_empty() {
                    flush(&mut lines, &mut cur, quote);
                }
                let indent = "  ".repeat(lists.len().saturating_sub(1));
                let marker = match lists.last_mut() {
                    Some(List { next: Some(n) }) => {
                        let m = format!("{n}. ");
                        *n += 1;
                        m
                    }
                    _ => "- ".to_owned(),
                };
                cur.push_str(&indent);
                cur.push_str(&marker);
            }
            ("li", true) => flush(&mut lines, &mut cur, quote),
            ("ul", false) => lists.push(List { next: None }),
            ("ol", false) => {
                let start = attr(tag, "start").and_then(|s| s.parse().ok()).unwrap_or(1);
                lists.push(List { next: Some(start) });
            }
            ("ul" | "ol", true) => {
                lists.pop();
            }
            ("a", false) => href = attr(tag, "href").map(|h| (decoded(&h), cur.len())),
            ("a", true) => {
                if let Some((h, at)) = href.take() {
                    let label = cur.get(at..).unwrap_or("").trim().to_owned();
                    let bare = h.strip_prefix("mailto:").unwrap_or(&h);
                    if !h.is_empty() && label != h && label != bare {
                        cur.push_str(&format!(" <{h}>"));
                    }
                }
            }
            ("pre", false) => pre = true,
            ("pre", true) => pre = false,
            _ => {}
        }
        if block {
            if !cur.trim().is_empty() {
                flush(&mut lines, &mut cur, quote);
            }
            cur.clear();
            match (name.as_str(), closing) {
                ("blockquote", false) => {
                    blank(&mut lines, quote);
                    quote += 1;
                }
                ("blockquote", true) => {
                    quote = quote.saturating_sub(1);
                    blank(&mut lines, quote);
                }
                ("hr", _) => {
                    blank(&mut lines, quote);
                    lines.push(format!("{}----", "> ".repeat(quote)));
                    blank(&mut lines, quote);
                }
                ("ul" | "ol", _) if !lists.is_empty() => {}
                _ => blank(&mut lines, quote),
            }
        }
    }
    if !cur.trim().is_empty() {
        flush(&mut lines, &mut cur, quote);
    }
    while lines
        .last()
        .is_some_and(|l| l.trim_start_matches('>').trim().is_empty())
    {
        lines.pop();
    }
    while lines
        .first()
        .is_some_and(|l| l.trim_start_matches('>').trim().is_empty())
    {
        lines.remove(0);
    }
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

fn decoded(s: &str) -> String {
    let mut out = String::new();
    decode(s, &mut out);
    out
}

/// Text zwischen Tags: Leerraum wie im Browser zusammenfassen (außer `pre`).
fn push_text(cur: &mut String, raw: &str, pre: bool) {
    let mut s = String::new();
    decode(raw, &mut s);
    if pre {
        cur.push_str(&s.replace('\u{a0}', " "));
        return;
    }
    for c in s.chars() {
        if c.is_whitespace() && c != '\u{a0}' {
            if !cur.ends_with([' ', '\n']) && !cur.is_empty() {
                cur.push(' ');
            }
        } else if c == '\u{a0}' {
            cur.push(' ');
        } else {
            cur.push(c);
        }
    }
}

/// Wert eines Attributs aus einem bereinigten Start-Tag (`name="wert"`).
fn attr(tag: &str, name: &str) -> Option<String> {
    let key = format!("{name}=\"");
    let i = tag.find(&key)? + key.len();
    let end = tag[i..].find('"')?;
    Some(tag[i..i + end].to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowlist_entfernt_gefaehrliches() {
        let boese = r#"<p onclick="x()" style="color:red" class="a">Hallo <b>fett</b></p>
<script>alert(1)</script><style>p{}</style><img src="https://tracker.example.org/p.gif">
<a href="javascript:alert(2)">j</a><a href="file:///etc/passwd">f</a><a href="/rel">r</a>
<a href="https://example.org/" target="_blank">ok</a><a href="mailto:bob@example.org">m</a>
<iframe src="https://example.org"></iframe><form><input value="x"></form><!-- k -->
<svg><use href="x"/></svg><h1>Ü</h1><ol start="3"><li>c</li></ol><table><tr><td>t</td></tr></table>"#;
        let c = sanitize(boese).unwrap();
        for bad in [
            "onclick",
            "style",
            "class",
            "<script",
            "alert(1)",
            "<img",
            "tracker",
            "javascript:",
            "file:",
            "/rel",
            "target",
            "<iframe",
            "<form",
            "<input",
            "<!--",
            "<svg",
            "<table",
            "p{}",
        ] {
            assert!(!c.contains(bad), "{bad} in {c}");
        }
        assert!(c.contains("<b>fett</b>"));
        assert!(c.contains(r#"<a href="https://example.org/" rel="noopener noreferrer">ok</a>"#));
        assert!(c.contains(r#"href="mailto:bob@example.org""#));
        assert!(c.contains(r#"<ol start="3">"#));
        assert!(c.contains("<h1>Ü</h1>"));
        assert!(c.contains("t"), "Tabelleninhalt bleibt als Text");
    }

    #[test]
    fn zu_gross_abgelehnt() {
        let s = "a".repeat(MAX_BODY + 1);
        assert!(sanitize(&s).is_err());
    }

    #[test]
    fn textfassung() {
        let c = sanitize(
            "<h2>Plan</h2><p>Hallo &amp; <strong>willkommen</strong>,<br>zweite Zeile</p>\
             <ul><li>eins</li><li>zwei<ol><li>a</li><li>b</li></ol></li></ul>\
             <p>Siehe <a href=\"https://example.org/x\">Seite</a> und <a href=\"https://example.org/\">https://example.org/</a></p>\
             <blockquote><p>Zitat 1</p><blockquote><p>tiefer</p></blockquote></blockquote><p>Ende</p>",
        )
        .unwrap();
        let t = to_text(&c);
        assert_eq!(
            t,
            "Plan\n\nHallo & willkommen,\nzweite Zeile\n\n- eins\n- zwei\n  1. a\n  2. b\n\n\
             Siehe Seite <https://example.org/x> und https://example.org/\n\n\
             > Zitat 1\n>\n> > tiefer\n\nEnde\n"
        );
    }

    #[test]
    fn entitaeten_und_leerraum() {
        assert_eq!(
            to_text("<p>a&nbsp;b   c &lt;x&gt; &#228;&#xE4;</p>"),
            "a b c <x> ää\n"
        );
        assert_eq!(to_text("<p>&bogus; &amp</p>"), "&bogus; &amp\n");
        assert_eq!(to_text(""), "\n");
    }
}
