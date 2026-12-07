//! Vertrag zur Oberfläche (#132): Felder in Varianten getaggter Enums
//! werden wie alle anderen Felder in camelCase geliefert. Vorher kamen
//! `collection_id`, `pending_error` und `sender_matches` an, die Oberfläche
//! las `collectionId` usw. (CalDAV-Termine ließen sich nicht bearbeiten).

use mailkern::dav::ItemView;
use mailkern::openpgp::message::Signature;

#[test]
fn termin_und_kontakt_in_camel_case() {
    let ev = ItemView::Event {
        id: 7,
        collection_id: 3,
        server: None,
        mine: None,
        pending: None,
        pending_error: Some("Zeitüberschreitung".into()),
    };
    let v = serde_json::to_value(&ev).unwrap();
    assert_eq!(v["kind"], "event");
    assert_eq!(v["collectionId"], 3);
    assert_eq!(v["pendingError"], "Zeitüberschreitung");
    assert!(v.get("collection_id").is_none() && v.get("pending_error").is_none());

    let ct = ItemView::Contact {
        id: 8,
        collection_id: 4,
        server: None,
        mine: None,
        pending: None,
        pending_error: None,
    };
    let v = serde_json::to_value(&ct).unwrap();
    assert_eq!(v["kind"], "contact");
    assert_eq!(v["collectionId"], 4);
    assert!(v.get("collection_id").is_none());
}

#[test]
fn signatur_absender_in_camel_case() {
    let s = Signature::Good {
        fingerprint: "AB".repeat(20),
        signer: "Bob <bob@example.org>".into(),
        sender_matches: true,
    };
    let v = serde_json::to_value(&s).unwrap();
    assert_eq!(v["kind"], "good");
    assert_eq!(v["senderMatches"], true);
    assert!(v.get("sender_matches").is_none());
    let u = serde_json::to_value(Signature::UnknownKey { issuer: "X".into() }).unwrap();
    assert_eq!(u["kind"], "unknownKey");
}
