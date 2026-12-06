//! Eigene Termine mit Teilnehmern (Issue #83): Teilnehmer setzen,
//! Einladung/Absage bauen, Antworten (`METHOD:REPLY`) nur unter den
//! Bedingungen übernehmen. Nur synthetische Adressen (example.org).

use mailkern::dav::ical::{self, EventInput, Timing};
use mailkern::dav::invite::{self, Organizer};

const T0: i64 = 1_800_000_000;

fn input(summary: &str, start: i64) -> EventInput {
    EventInput {
        summary: summary.into(),
        location: "Raum 2".into(),
        description: String::new(),
        timing: Timing::Timed {
            start,
            end: start + 3600,
        },
    }
}

fn org() -> Organizer {
    Organizer {
        email: "alice@example.org".into(),
        name: "Alice Beispiel".into(),
    }
}

fn own() -> Vec<String> {
    vec!["Alice@Example.org".into()]
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| (*x).to_owned()).collect()
}

/// Neuer Termin mit Bob und Carl.
fn neu() -> String {
    let data = ical::new_event("t1@secure-mail-client", &input("Planung", T0), T0).unwrap();
    let plan = invite::plan_invites(
        None,
        &data,
        &org(),
        &s(&["bob@example.org", "Carl <carl@example.org>"]),
    )
    .unwrap();
    assert_eq!(plan.request_to, s(&["bob@example.org", "carl@example.org"]));
    assert!(plan.cancel_to.is_empty());
    plan.data
}

fn reply(uid: &str, attendee: &str, partstat: &str, seq: u32) -> Vec<u8> {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Test//DE\r\nMETHOD:REPLY\r\nBEGIN:VEVENT\r\nUID:{uid}\r\nDTSTAMP:20270115T080000Z\r\nSEQUENCE:{seq}\r\nORGANIZER:mailto:alice@example.org\r\nATTENDEE;PARTSTAT={partstat}:mailto:{attendee}\r\nSUMMARY:Anders benannt\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
    )
    .into_bytes()
}

fn status(raw: &str, who: &str) -> (String, Option<String>) {
    let p = invite::people(raw);
    let a = p.attendees.into_iter().find(|a| a.email == who).unwrap();
    (a.status, a.via)
}

#[test]
fn neuer_termin_mit_teilnehmern() {
    let data = neu();
    let p = invite::people(&data);
    assert_eq!(p.organizer.as_ref().unwrap().email, "alice@example.org");
    assert_eq!(p.organizer.unwrap().name, "Alice Beispiel");
    assert_eq!(p.attendees.len(), 2);
    assert!(p.attendees.iter().all(|a| a.status == "needs-action"));
    // Der CalDAV-Server verschickt nicht selbst (RFC 6638 7.1).
    assert_eq!(data.matches("SCHEDULE-AGENT=CLIENT").count(), 2);
    assert_eq!(
        invite::own_organizer(&data, &own()).as_deref(),
        Some("alice@example.org")
    );
    // Einladung: METHOD:REQUEST, ohne eigene/Server-Parameter.
    let req = invite::request(&data).unwrap();
    assert!(req.contains("METHOD:REQUEST"));
    assert!(req.contains("ATTENDEE") && req.contains("ORGANIZER"));
    assert!(!req.contains("SCHEDULE-AGENT") && !req.contains("X-SMC-"));
    // Gespeichertes Objekt hat kein METHOD (CalDAV).
    assert!(!data.contains("METHOD"));
}

#[test]
fn ungueltige_teilnehmer_und_grenzen() {
    let data = ical::new_event("t2@secure-mail-client", &input("X", T0), T0).unwrap();
    assert!(invite::plan_invites(None, &data, &org(), &s(&["kein-at"])).is_err());
    assert!(invite::plan_invites(None, &data, &org(), &s(&["a@b@example.org"])).is_err());
    let viele: Vec<String> = (0..101).map(|i| format!("p{i}@example.org")).collect();
    assert!(invite::plan_invites(None, &data, &org(), &viele).is_err());
    // Organisator selbst und Dubletten werden übergangen.
    let plan = invite::plan_invites(
        None,
        &data,
        &org(),
        &s(&["alice@example.org", "BOB@example.org", "bob@example.org"]),
    )
    .unwrap();
    assert_eq!(plan.request_to, s(&["bob@example.org"]));
    // Ohne Teilnehmer bleibt das Objekt unverändert.
    let plan = invite::plan_invites(None, &data, &org(), &[]).unwrap();
    assert_eq!(plan.data, data);
    assert!(plan.request_to.is_empty());
}

#[test]
fn aenderungen_teilnehmer_und_zeit() {
    let data = neu();
    // Bob sagt zu.
    let r = invite::apply_reply(
        &data,
        &reply("t1@secure-mail-client", "bob@example.org", "ACCEPTED", 0),
        "Bob <bob@example.org>",
        &own(),
        true,
    )
    .unwrap()
    .unwrap();
    let data = r.data;

    // Nur Teilnehmer ändern: Dora neu, Carl entfernt; Bob behält „zugesagt“.
    let upd = ical::update_event(&data, &input("Planung", T0), T0 + 10).unwrap();
    let plan = invite::plan_invites(
        Some(&data),
        &upd,
        &org(),
        &s(&["bob@example.org", "dora@example.org"]),
    )
    .unwrap();
    assert_eq!(plan.request_to, s(&["dora@example.org"]));
    assert_eq!(plan.cancel_to, s(&["carl@example.org"]));
    assert_eq!(status(&plan.data, "bob@example.org").0, "accepted");
    // Absage an Carl aus dem bisherigen Objekt.
    let c = invite::cancel(&data, &plan.cancel_to, T0 + 10).unwrap();
    assert!(c.contains("METHOD:CANCEL") && c.contains("STATUS:CANCELLED"));
    assert!(c.contains("carl@example.org") && !c.contains("bob@example.org"));
    let data = plan.data;

    // Titel ändern: Einladung an alle, Status bleibt.
    let upd = ical::update_event(&data, &input("Planung Nord", T0), T0 + 20).unwrap();
    let plan = invite::plan_invites(
        Some(&data),
        &upd,
        &org(),
        &s(&["bob@example.org", "dora@example.org"]),
    )
    .unwrap();
    assert_eq!(plan.request_to, s(&["bob@example.org", "dora@example.org"]));
    assert_eq!(status(&plan.data, "bob@example.org").0, "accepted");
    let data = plan.data;

    // Zeit ändern: Einladung an alle, Status wieder offen.
    let upd = ical::update_event(&data, &input("Planung Nord", T0 + 7200), T0 + 30).unwrap();
    let plan = invite::plan_invites(
        Some(&data),
        &upd,
        &org(),
        &s(&["bob@example.org", "dora@example.org"]),
    )
    .unwrap();
    assert_eq!(plan.request_to.len(), 2);
    assert_eq!(
        status(&plan.data, "bob@example.org"),
        ("needs-action".into(), None)
    );
    let data = plan.data;

    // Alle Teilnehmer entfernen: Absage an alle, kein Organisator mehr.
    let upd = ical::update_event(&data, &input("Planung Nord", T0 + 7200), T0 + 40).unwrap();
    let plan = invite::plan_invites(Some(&data), &upd, &org(), &[]).unwrap();
    assert_eq!(plan.cancel_to.len(), 2);
    assert!(invite::people(&plan.data).organizer.is_none());
}

#[test]
fn fremder_organisator_darf_teilnehmer_nicht_aendern() {
    let fremd = Organizer {
        email: "mallory@example.org".into(),
        name: String::new(),
    };
    let data = neu();
    let upd = ical::update_event(&data, &input("Planung", T0), T0 + 1).unwrap();
    assert!(invite::plan_invites(Some(&data), &upd, &fremd, &s(&["bob@example.org"])).is_err());
}

#[test]
fn antwort_wird_uebernommen() {
    let data = neu();
    let r = invite::apply_reply(
        &data,
        &reply("t1@secure-mail-client", "carl@example.org", "TENTATIVE", 0),
        "carl@example.org",
        &own(),
        false,
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        (r.attendee.as_str(), r.status.as_str()),
        ("carl@example.org", "tentative")
    );
    assert_eq!(
        status(&r.data, "carl@example.org"),
        ("tentative".into(), Some("unsigned".into()))
    );
    // Nur der Status: Titel aus der Antwort wird nicht übernommen.
    assert_eq!(ical::event(&r.data).unwrap().summary, "Planung");
    assert_eq!(status(&r.data, "bob@example.org").0, "needs-action");
    // Gleiche Antwort noch einmal: nichts zu tun.
    assert!(
        invite::apply_reply(
            &r.data,
            &reply("t1@secure-mail-client", "carl@example.org", "TENTATIVE", 0),
            "carl@example.org",
            &own(),
            false
        )
        .unwrap()
        .is_none()
    );
    // Absage (signiert) ersetzt den Status.
    let r2 = invite::apply_reply(
        &r.data,
        &reply("t1@secure-mail-client", "carl@example.org", "DECLINED", 0),
        "carl@example.org",
        &own(),
        true,
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        status(&r2.data, "carl@example.org"),
        ("declined".into(), Some("signed".into()))
    );
    assert_eq!(
        invite::reply_uid(&reply(
            "t1@secure-mail-client",
            "x@example.org",
            "ACCEPTED",
            0
        ))
        .as_deref(),
        Some("t1@secure-mail-client")
    );
}

/// Missbrauchsfälle: Nichts davon darf den Termin ändern.
#[test]
fn antworten_die_nicht_uebernommen_werden() {
    let data = neu();
    let uid = "t1@secure-mail-client";
    let none = |reply: Vec<u8>, sender: &str, own: &[String]| {
        assert!(
            invite::apply_reply(&data, &reply, sender, own, false)
                .unwrap()
                .is_none(),
            "{sender}"
        );
    };
    // Absender ist nicht der antwortende Teilnehmer (gefälschte Antwort).
    none(
        reply(uid, "bob@example.org", "ACCEPTED", 0),
        "mallory@example.org",
        &own(),
    );
    // Teilnehmer steht nicht im Termin.
    none(
        reply(uid, "mallory@example.org", "ACCEPTED", 0),
        "mallory@example.org",
        &own(),
    );
    // Andere UID.
    none(
        reply("anders@example.org", "bob@example.org", "ACCEPTED", 0),
        "bob@example.org",
        &own(),
    );
    // Termin gehört nicht uns (Organisator ist keine eigene Adresse).
    none(
        reply(uid, "bob@example.org", "ACCEPTED", 0),
        "bob@example.org",
        &s(&["eve@example.org"]),
    );
    // Unzulässiger Status.
    none(
        reply(uid, "bob@example.org", "DELEGATED", 0),
        "bob@example.org",
        &own(),
    );
    none(
        reply(uid, "bob@example.org", "NEEDS-ACTION", 0),
        "bob@example.org",
        &own(),
    );
    // Keine Antwort (METHOD:REQUEST).
    let req = String::from_utf8(reply(uid, "bob@example.org", "ACCEPTED", 0))
        .unwrap()
        .replace("METHOD:REPLY", "METHOD:REQUEST");
    none(req.into_bytes(), "bob@example.org", &own());
    // Mehrere Teilnehmer in einer Antwort.
    let two = String::from_utf8(reply(uid, "bob@example.org", "ACCEPTED", 0))
        .unwrap()
        .replace(
            "SUMMARY:",
            "ATTENDEE;PARTSTAT=ACCEPTED:mailto:carl@example.org\r\nSUMMARY:",
        );
    none(two.into_bytes(), "bob@example.org", &own());
    // Unlesbar oder zu groß.
    none(
        b"\xff\xfe kein Kalender".to_vec(),
        "bob@example.org",
        &own(),
    );
    none(vec![b'A'; invite::MAX_ICS + 1], "bob@example.org", &own());
}

#[test]
fn antwort_auf_aeltere_einladung_wird_verworfen() {
    let data = neu();
    // Zeit geändert: neue Einladung mit höherer Folgenummer.
    let upd = ical::update_event(&data, &input("Planung", T0 + 3600), T0 + 5).unwrap();
    let plan = invite::plan_invites(
        Some(&data),
        &upd,
        &org(),
        &s(&["bob@example.org", "carl@example.org"]),
    )
    .unwrap();
    let seq = invite::people(&plan.data).sequence;
    assert!(seq >= 1);
    // Verspätete Zusage zur alten Zeit (SEQUENCE 0): verworfen.
    assert!(
        invite::apply_reply(
            &plan.data,
            &reply("t1@secure-mail-client", "bob@example.org", "ACCEPTED", 0),
            "bob@example.org",
            &own(),
            false
        )
        .unwrap()
        .is_none()
    );
    // Zusage zur neuen Einladung: übernommen.
    assert!(
        invite::apply_reply(
            &plan.data,
            &reply("t1@secure-mail-client", "bob@example.org", "ACCEPTED", seq),
            "bob@example.org",
            &own(),
            false
        )
        .unwrap()
        .is_some()
    );
}

/// Rundlauf: Einladung (REQUEST) → Antwort des eingeladenen Clients über
/// den vorhandenen Antwortpfad (`invite::reply`) → Übernahme beim
/// Organisator.
#[test]
fn rundlauf_einladung_antwort() {
    let data = neu();
    let req = invite::request(&data).unwrap();
    let cal = invite::parse_ics(req.as_bytes(), &jiff::tz::TimeZone::UTC).unwrap();
    assert_eq!(cal.method.as_deref(), Some("REQUEST"));
    let ev = &cal.events[0];
    assert_eq!(ev.organizer.as_ref().unwrap().email, "alice@example.org");
    let bob = s(&["bob@example.org"]);
    let me = invite::invited_as(&cal, ev, &bob).unwrap();
    let antwort = invite::reply(
        cal.object(0).unwrap(),
        me,
        invite::Response::Accepted,
        T0 + 60,
    )
    .unwrap();
    let r = invite::apply_reply(
        &data,
        antwort.as_bytes(),
        "Bob <bob@example.org>",
        &own(),
        true,
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        status(&r.data, "bob@example.org"),
        ("accepted".into(), Some("signed".into()))
    );
}

#[test]
fn absenderadresse() {
    assert_eq!(
        invite::sender_address("Bob Beispiel <Bob@Example.org>"),
        "bob@example.org"
    );
    assert_eq!(invite::sender_address("bob@example.org"), "bob@example.org");
    assert_eq!(
        invite::sender_address("\"x <y>\" <bob@example.org>"),
        "bob@example.org"
    );
}

// ---------------------------------------------------------------------------
// Auswahl der Nachrichten, die beim Abgleich auf Antworten geprüft werden.

mod abgleich {
    use std::sync::Arc;

    use mailkern::account::{self, NewAccount, Security, Server};
    use mailkern::store::{self, Db, VaultDb};
    use mailkern::sync;
    use mailkern::tls::Trust;
    use testserver::imap::{Config, ImapServer, Misbehavior, Mode, Shared};
    use testserver::{HOST, TestCa, random_secret};
    use tresor::{KdfParams, Vault};

    fn mail(subject: &str, extra: &str) -> Vec<u8> {
        format!("From: bob@example.org\r\nTo: alice@example.org\r\nSubject: {subject}\r\nMessage-ID: <{subject}@example.org>\r\n{extra}\r\nText\r\n").into_bytes()
    }

    #[tokio::test]
    async fn nur_kalenderteile_und_verschluesselte_ab_marke() {
        let tmp = tempfile::tempdir().unwrap();
        let vault = Arc::new(
            Vault::create(
                &tmp.path().join("t"),
                &random_secret(),
                KdfParams::RECOMMENDED,
            )
            .unwrap(),
        );
        let ca = TestCa::new("Test-CA Teilnehmer");
        let store: Shared = Default::default();
        store.lock().unwrap().add(
            "INBOX",
            &mail("alt", "Content-Type: text/calendar; method=REPLY\r\n"),
            &[],
        );
        let user = "alice@example.org".to_string();
        let password = random_secret();
        let server = ImapServer::start(Config {
            mode: Mode::ImplicitTls,
            tls: ca.server_config(&[HOST]),
            user: user.clone(),
            password: password.clone(),
            misbehavior: Misbehavior::None,
            store: store.clone(),
        })
        .await;
        let db = VaultDb::new(vault.clone()).unwrap();
        let s = |h: &str| Server {
            host: h.into(),
            port: 993,
            security: Security::Tls,
        };
        let acc = db
            .run(|c| {
                account::create(
                    c,
                    NewAccount {
                        name: "Alice".into(),
                        email: user.clone(),
                        username: user.clone(),
                        imap: s("imap.example.org"),
                        smtp: s("smtp.example.org"),
                    },
                )
            })
            .unwrap()
            .id;
        let srv = Server {
            host: HOST.into(),
            port: server.port(),
            security: Security::Tls,
        };
        let abgleich = || async {
            let mut sess =
                mailkern::imap::connect(&srv, &user, &password, &Trust::Roots(vec![ca.root()]))
                    .await
                    .unwrap();
            sync::sync_account(&mut sess, &acc, &db).await.unwrap();
            let _ = sess.logout().await;
        };
        abgleich().await;
        let mark = db.run(|c| store::inbox_mark(c, &acc)).unwrap().unwrap();
        {
            let mut st = store.lock().unwrap();
            st.add(
                "INBOX",
                &mail("antwort", "Content-Type: text/calendar; method=REPLY\r\n"),
                &[],
            );
            st.add(
                "INBOX",
                &mail("normal", "Content-Type: text/plain\r\n"),
                &[],
            );
            st.add(
                "INBOX",
                &mail("geheim", "Content-Type: multipart/encrypted; protocol=\"application/pgp-encrypted\"; boundary=x\r\n"),
                &[],
            );
        }
        abgleich().await;
        let ids = db
            .run(|c| store::new_inbox_calendar_candidates(c, &acc, mark, 50))
            .unwrap();
        let subjects: Vec<String> = ids
            .iter()
            .map(|id| {
                db.run(|c| store::message_raw(c, &acc, *id))
                    .unwrap()
                    .map(|r| {
                        String::from_utf8_lossy(&r)
                            .lines()
                            .find(|l| l.starts_with("Subject:"))
                            .unwrap_or("")
                            .to_owned()
                    })
                    .unwrap()
            })
            .collect();
        // Nicht: Nachrichten vor der Marke und reine Textnachrichten.
        assert_eq!(
            subjects,
            vec!["Subject: antwort".to_owned(), "Subject: geheim".to_owned()]
        );
        assert_eq!(
            db.run(|c| store::new_inbox_calendar_candidates(c, &acc, mark, 1))
                .unwrap()
                .len(),
            1
        );
    }
}
