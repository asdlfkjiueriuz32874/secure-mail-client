//! #199 (RUSTSEC-2026-0716, ammonia < 4.2.7): `<set>` und andere
//! Animationselemente in SVG- bzw. MathML-Namensräumen dürfen die
//! Bereinigung weder in der Anzeige noch beim Schreiben überstehen.

use mailkern::{html, html_view};

const ANGRIFFE: &[&str] = &[
    r#"<svg xmlns="http://www.w3.org/2000/svg"><a><set attributeName="href" to="javascript:alert(1)"></set><text y="30">Klick</text></a></svg>"#,
    r#"<svg><set attributeName="onmouseover" to="alert(1)" onbegin="alert(2)"/></svg>"#,
    r#"<math><mtext><svg><set attributeName="href" to="javascript:alert(3)"/></svg></mtext></math>"#,
    r#"<math><annotation-xml encoding="text/html"><svg><set attributeName="href" to="javascript:alert(4)"/></svg></annotation-xml></math>"#,
    r#"<p>vorher</p><set attributeName="href" to="javascript:alert(5)"></set><a href="https://example.org/">Link</a>"#,
    r#"<svg><animate attributeName="href" values="javascript:alert(6)"/></svg>"#,
    r#"<table><svg><set attributeName="href" to="javascript:alert(7)"/></svg></table>"#,
];

fn sauber(name: &str, out: &str) {
    let l = out.to_ascii_lowercase();
    for verboten in [
        "<set",
        "<svg",
        "<math",
        "<animate",
        "javascript:",
        "onbegin",
        "onmouseover",
        "attributename",
    ] {
        assert!(!l.contains(verboten), "{name}: {verboten} in {out}");
    }
}

#[test]
fn anzeige_entfernt_set_in_fremden_namensraeumen() {
    for (i, a) in ANGRIFFE.iter().enumerate() {
        let r = html_view::render_fragment(a).unwrap();
        sauber(&format!("Anzeige {i}"), &r.html);
        assert!(
            r.links
                .iter()
                .all(|l| !l.href.to_ascii_lowercase().starts_with("javascript"))
        );
    }
}

#[test]
fn schreiben_entfernt_set_in_fremden_namensraeumen() {
    for (i, a) in ANGRIFFE.iter().enumerate() {
        let out = html::sanitize(a).unwrap();
        sauber(&format!("Schreiben {i}"), &out);
    }
    // Erlaubter Inhalt bleibt erhalten.
    let out = html::sanitize(ANGRIFFE[4]).unwrap();
    assert!(out.contains("vorher") && out.contains("https://example.org/"));
}
