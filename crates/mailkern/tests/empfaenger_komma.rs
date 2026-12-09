//! #150: Der Kern nimmt Empfänger mit quotiertem Namen (Komma, Semikolon)
//! und Umlauten an; zerlegte Hälften bleiben ungültig.

use mailkern::send;

#[test]
fn quotierte_namen_und_umlaute() {
    let ok = send::recipient_emails(&[
        "\"Holzmann, Andreas\" <andreas@example.org>".into(),
        "\"Team; Vertrieb\" <vertrieb@example.org>".into(),
        "Jörg Müller <joerg@example.org>".into(),
        "bob@example.org".into(),
    ]);
    assert_eq!(
        ok,
        // sortiert, ohne Doppelte
        [
            "andreas@example.org",
            "bob@example.org",
            "joerg@example.org",
            "vertrieb@example.org"
        ]
    );
    // So kamen die Hälften bisher beim Kern an: beide ungültig.
    let kaputt = send::recipient_emails(&[
        "\"Holzmann".into(),
        "Andreas\" <andreas@example.org>".into(),
    ]);
    assert!(kaputt.is_empty(), "{kaputt:?}");
}
