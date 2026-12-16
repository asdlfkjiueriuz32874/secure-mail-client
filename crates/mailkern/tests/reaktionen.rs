//! Reaktionen (#165, RFC 9078): Senden nur aus der Auswahl und mit den
//! Schutzregeln einer Antwort; eingehende Reaktionen nur, wenn sie streng
//! dem Format entsprechen; eigene erst nach Annahme durch den SMTP-Server.
//! Nur synthetische Konten und Nachrichten.

use std::sync::Arc;
use std::time::{Duration, Instant};

use mailkern::account::{self, Account, NewAccount, Security, Server};
use mailkern::reactions::{self, Reaction};
use mailkern::send::{self, KeySet, Protection, ReactionDraft, Status};
use mailkern::store::{Db, VaultDb};
use mailkern::tls::Trust;
use mailkern::{Error, imap, mime, sync};
use testserver::imap::{self as fake_imap, ImapServer, Shared};
use testserver::smtp::{self as fake_smtp, Misbehavior, SmtpServer};
use testserver::{HOST, TestCa, random_secret};
use tresor::{KdfParams, Vault};

const USER: &str = "alice@example.org";

const ORIGINAL: &[u8] = b"From: Bob <bob@example.org>\r\nTo: alice@example.org\r\nSubject: Frage\r\nDate: Mon, 14 Dec 2026 09:00:00 +0000\r\nMessage-ID: <f1@example.org>\r\n\r\nText\r\n";

/// Reaktion nach RFC 9078 (einteilig).
fn reaktion(from: &str, target: &str, date: &str, emoji: &str) -> Vec<u8> {
    format!(
        "From: {from}\r\nTo: alice@example.org\r\nSubject: Re: Frage\r\nDate: {date}\r\nIn-Reply-To: {target}\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Disposition: reaction\r\n\r\n{emoji}\r\n"
    )
    .into_bytes()
}

/// Reaktion als Teil eines `multipart/mixed` mit zusätzlichem Text.
fn reaktion_mehrteilig(from: &str, target: &str, emoji: &str) -> Vec<u8> {
    format!(
        "From: {from}\r\nTo: alice@example.org\r\nSubject: Re: Frage\r\nDate: Mon, 14 Dec 2026 11:00:00 +0000\r\nIn-Reply-To: {target}\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"b\"\r\n\r\n--b\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nPrima!\r\n--b\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Disposition: reaction\r\n\r\n{emoji}\r\n--b--\r\n"
    )
    .into_bytes()
}

struct Env {
    _tmp: tempfile::TempDir,
    vault: Arc<Vault>,
    ca: TestCa,
    password: String,
    smtp: SmtpServer,
    _imap: ImapServer,
    account: Account,
}

async fn env(smtp: Misbehavior, inbox: &[Vec<u8>]) -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let vault = Arc::new(
        Vault::create(
            &tmp.path().join("t"),
            &random_secret(),
            KdfParams::RECOMMENDED,
        )
        .unwrap(),
    );
    let ca = TestCa::new("Test-CA Reaktionen");
    let password = random_secret();
    let store: Shared = Default::default();
    store.lock().unwrap().add("INBOX", ORIGINAL, &[]);
    for m in inbox {
        store.lock().unwrap().add("INBOX", m, &[]);
    }
    let imap = ImapServer::start(fake_imap::Config {
        mode: fake_imap::Mode::ImplicitTls,
        tls: ca.server_config(&[HOST]),
        user: USER.into(),
        password: password.clone(),
        misbehavior: fake_imap::Misbehavior::None,
        store: store.clone(),
    })
    .await;
    let smtp_srv = SmtpServer::start(fake_smtp::Config {
        mode: fake_smtp::Mode::ImplicitTls,
        tls: ca.server_config(&[HOST]),
        user: USER.into(),
        password: password.clone(),
        misbehavior: smtp,
    })
    .await;
    let srv = |port| Server {
        host: HOST.into(),
        port,
        security: Security::Tls,
    };
    let db = VaultDb::new(vault.clone()).unwrap();
    let account = db
        .run(|c| {
            account::create(
                c,
                NewAccount {
                    name: "Alice".into(),
                    email: USER.into(),
                    username: USER.into(),
                    imap: srv(imap.port()),
                    smtp: srv(smtp_srv.port()),
                },
            )
        })
        .unwrap();
    let e = Env {
        _tmp: tmp,
        vault,
        ca,
        password,
        smtp: smtp_srv,
        _imap: imap,
        account,
    };
    let mut s = imap::connect(&e.account.imap, USER, &e.password, &e.trust())
        .await
        .unwrap();
    sync::sync_account(&mut s, &e.account.id, &e.db())
        .await
        .unwrap();
    let _ = s.logout().await;
    e
}

impl Env {
    fn db(&self) -> VaultDb {
        VaultDb::new(self.vault.clone()).unwrap()
    }
    fn trust(&self) -> Trust {
        Trust::Roots(vec![self.ca.root()])
    }
    /// Lokale Nummer der Nachricht mit dieser Message-ID.
    fn id_of(&self, message_id: &str) -> i64 {
        let mid = message_id.to_owned();
        let acc = self.account.id.clone();
        self.db()
            .run(move |c| {
                Ok(c.query_row(
                    "SELECT id FROM messages WHERE account_id = ?1 AND message_id IN (?2, trim(?2, '<>'))",
                    rusqlite::params![acc, mid],
                    |r| r.get(0),
                )?)
            })
            .unwrap()
    }
    fn reactions(&self) -> Vec<Reaction> {
        let id = self.id_of("<f1@example.org>");
        self.db()
            .run(|c| reactions::list(c, &self.account.id, id))
            .unwrap()
    }
    /// Reaktion von Alice auf die Originalnachricht in den Postausgang.
    fn queue(&self, emoji: &str) -> i64 {
        let out = send::compose_reaction(
            &self.account,
            ReactionDraft {
                to: vec!["bob@example.org".into()],
                subject: "Re: Frage".into(),
                in_reply_to: "<f1@example.org>".into(),
                references: vec!["<f1@example.org>".into()],
                emoji: emoji.into(),
            },
            Protection::default(),
            false,
            &KeySet::default(),
        )
        .unwrap();
        let e = emoji.to_owned();
        self.db()
            .run(move |c| {
                let ids = send::enqueue_with_draft(c, &self.account.id, &out, None, None)?;
                reactions::tag_outbox(c, &ids, "<f1@example.org>", &e)?;
                Ok(ids[0])
            })
            .unwrap()
    }
    async fn deliver(&self, id: i64) -> Status {
        let st = send::deliver(&self.db(), &self.account, &self.password, &self.trust(), id)
            .await
            .unwrap();
        self.db()
            .run(|c| reactions::apply_accepted(c, &self.account.id, id))
            .unwrap();
        st
    }
}

fn kurz(r: &[Reaction]) -> Vec<(String, String, bool, bool)> {
    r.iter()
        .map(|x| (x.emoji.clone(), x.from.clone(), x.own, x.pending))
        .collect()
}

// ------------------------------------------------------------ Empfangen

#[tokio::test]
async fn eingehende_reaktionen_erscheinen_an_der_originalnachricht() {
    let e = env(
        Misbehavior::None,
        &[
            reaktion(
                "Carol <carol@example.org>",
                "<f1@example.org>",
                "Mon, 14 Dec 2026 10:00:00 +0000",
                "👍",
            ),
            // Spätere Reaktion desselben Absenders ersetzt die frühere.
            reaktion(
                "Carol <carol@example.org>",
                "<f1@example.org>",
                "Mon, 14 Dec 2026 12:00:00 +0000",
                "❤️",
            ),
            reaktion_mehrteilig("Dave <dave@example.org>", "<f1@example.org>", "🎉"),
        ],
    )
    .await;
    assert_eq!(
        kurz(&e.reactions()),
        vec![
            (
                "❤️".into(),
                "Carol <carol@example.org>".into(),
                false,
                false
            ),
            ("🎉".into(), "Dave <dave@example.org>".into(), false, false),
        ]
    );
}

/// Missbrauchsfall: Mails, die wie Reaktionen aussehen, aber Text,
/// unsichtbare oder Richtungszeichen enthalten, keinen oder mehrere Bezüge
/// haben, bleiben gewöhnliche Mails und erzeugen keine Reaktion.
#[tokio::test]
async fn ungueltige_reaktionen_werden_ignoriert() {
    let d = "Mon, 14 Dec 2026 10:00:00 +0000";
    let e = env(
        Misbehavior::None,
        &[
            reaktion("m1@example.org", "<f1@example.org>", d, "Bitte hier klicken"),
            reaktion("m2@example.org", "<f1@example.org>", d, "\u{202E}👍"),
            reaktion("m3@example.org", "<f1@example.org>", d, "👍\u{200B}"),
            reaktion("m4@example.org", "<f1@example.org>", d, &"👍".repeat(20)),
            reaktion("m5@example.org", "<f1@example.org> <f0@example.org>", d, "👍"),
            reaktion("m6@example.org", "", d, "👍"),
            reaktion("m7@example.org", "<f1@example.org>", d, "\u{FE0F}"),
            reaktion("m8@example.org, m9@example.org", "<f1@example.org>", d, "👍"),
            // Falscher Typ: HTML-Teil mit Reaktions-Disposition.
            b"From: m10@example.org\r\nIn-Reply-To: <f1@example.org>\r\nContent-Type: text/html; charset=utf-8\r\nContent-Disposition: reaction\r\n\r\n<b>x</b>\r\n".to_vec(),
            // Verschlüsselt: wird nicht ausgewertet.
            b"From: m11@example.org\r\nIn-Reply-To: <f1@example.org>\r\nContent-Type: multipart/encrypted; protocol=\"application/pgp-encrypted\"; boundary=\"e\"\r\n\r\n--e\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Disposition: reaction\r\n\r\n\xf0\x9f\x91\x8d\r\n--e--\r\n".to_vec(),
        ],
    )
    .await;
    assert_eq!(e.reactions(), vec![]);
    // Alle Mails sind angekommen (Original und 10 Versuche), nur eben
    // nicht als Reaktion.
    let acc = e.account.id.clone();
    let n: i64 = e
        .db()
        .run(move |c| {
            Ok(c.query_row(
                "SELECT count(*) FROM messages WHERE account_id = ?1",
                rusqlite::params![acc],
                |r| r.get(0),
            )?)
        })
        .unwrap();
    assert_eq!(n, 11);
}

#[tokio::test]
async fn geloeschte_reaktionsnachricht_entfernt_die_reaktion() {
    let e = env(
        Misbehavior::None,
        &[reaktion(
            "carol@example.org",
            "<f1@example.org>",
            "Mon, 14 Dec 2026 10:00:00 +0000",
            "😮",
        )],
    )
    .await;
    assert_eq!(e.reactions().len(), 1);
    let acc = e.account.id.clone();
    e.db()
        .run(move |c| {
            c.execute(
                "DELETE FROM messages WHERE account_id = ?1 AND from_addr = 'carol@example.org'",
                rusqlite::params![acc],
            )?;
            Ok(())
        })
        .unwrap();
    assert_eq!(e.reactions(), vec![]);
}

#[tokio::test]
async fn fremdes_konto_sieht_die_reaktionen_nicht() {
    let e = env(Misbehavior::None, &[]).await;
    let id = e.id_of("<f1@example.org>");
    let r = e.db().run(|c| reactions::list(c, "anderes-konto", id));
    assert!(matches!(r, Err(Error::NotFound)), "{r:?}");
}

// ------------------------------------------------------------ Senden

#[tokio::test]
async fn eigene_reaktion_erst_wird_gesendet_dann_vermerkt() {
    let e = env(Misbehavior::None, &[]).await;
    let id = e.queue("👍");
    // Vor der Annahme: „wird gesendet“.
    assert_eq!(
        kurz(&e.reactions()),
        vec![("👍".into(), USER.into(), true, true)]
    );
    assert_eq!(e.deliver(id).await, Status::Accepted);
    assert_eq!(
        kurz(&e.reactions()),
        vec![("👍".into(), USER.into(), true, false)]
    );
    // Beim Absender kommt eine Antwort nach RFC 9078 an.
    let sent = e.smtp.log().accepted.last().cloned().unwrap();
    assert_eq!(sent.rcpt, vec!["bob@example.org".to_owned()]);
    let raw = String::from_utf8_lossy(&sent.data).to_string();
    assert!(raw.contains("Content-Disposition: reaction"), "{raw}");
    assert!(raw.contains("In-Reply-To: <f1@example.org>"), "{raw}");
    let s = mime::summarize(&sent.data).unwrap();
    assert_eq!(
        s.reaction,
        Some(reactions::Incoming {
            target: "<f1@example.org>".into(),
            sender: USER.into(),
            emoji: "👍".into(),
        })
    );
    // Neue Wahl ersetzt die alte.
    let id2 = e.queue("😢");
    assert_eq!(e.deliver(id2).await, Status::Accepted);
    assert_eq!(
        kurz(&e.reactions()),
        vec![("😢".into(), USER.into(), true, false)]
    );
}

#[tokio::test]
async fn abgelehnte_reaktion_wird_nicht_vermerkt() {
    let e = env(Misbehavior::RejectData, &[]).await;
    let id = e.queue("🎉");
    assert_eq!(e.deliver(id).await, Status::Rejected);
    assert_eq!(e.reactions(), vec![]);
}

fn acc() -> Account {
    let srv = Server {
        host: "mail.example.org".into(),
        port: 465,
        security: Security::Tls,
    };
    Account {
        id: "a1".into(),
        name: "Alice".into(),
        email: USER.into(),
        username: USER.into(),
        imap: srv.clone(),
        smtp: srv,
    }
}

fn draft(emoji: &str) -> ReactionDraft {
    ReactionDraft {
        to: vec!["bob@example.org".into()],
        subject: "Re: Frage".into(),
        in_reply_to: "<f1@example.org>".into(),
        references: vec![],
        emoji: emoji.into(),
    }
}

/// Missbrauchsfall: Die Oberfläche kann nur Emoji aus der Auswahl senden,
/// keinen Text, kein HTML, keine Folgen.
#[test]
fn senden_nur_aus_der_auswahl() {
    for bad in [
        "",
        "ok",
        "<b>x</b>",
        "👍👍",
        "👍\r\nBcc: x@example.org",
        "\u{202E}👍",
    ] {
        let r = send::compose_reaction(
            &acc(),
            draft(bad),
            Protection::default(),
            false,
            &KeySet::default(),
        );
        assert!(matches!(r, Err(Error::InvalidInput(_))), "{bad:?}: {r:?}");
    }
    for (ok, _) in reactions::CHOICES {
        send::compose_reaction(
            &acc(),
            draft(ok),
            Protection::default(),
            false,
            &KeySet::default(),
        )
        .unwrap();
    }
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    assert!(matches!(
        reactions::tag_outbox(&conn, &[1], "<f1@example.org>", "ok"),
        Err(Error::InvalidInput(_))
    ));
}

#[test]
fn senden_braucht_bezug_und_empfaenger() {
    let mut d = draft("👍");
    d.in_reply_to = String::new();
    let r = send::compose_reaction(&acc(), d, Protection::default(), false, &KeySet::default());
    assert!(matches!(r, Err(Error::InvalidInput(_))), "{r:?}");
    let mut d = draft("👍");
    d.in_reply_to = "<a b@example.org>".into();
    let r = send::compose_reaction(&acc(), d, Protection::default(), false, &KeySet::default());
    assert!(matches!(r, Err(Error::InvalidInput(_))), "{r:?}");
    let mut d = draft("👍");
    d.to.clear();
    let r = send::compose_reaction(&acc(), d, Protection::default(), false, &KeySet::default());
    assert!(matches!(r, Err(Error::InvalidInput(_))), "{r:?}");
}

/// Reaktion auf eine verschlüsselte Nachricht nie unverschlüsselt.
#[test]
fn reaktion_auf_verschluesselte_nachricht_nur_verschluesselt() {
    let r = send::compose_reaction(
        &acc(),
        draft("👍"),
        Protection {
            encrypt: false,
            sign: false,
        },
        true,
        &KeySet::default(),
    );
    assert!(matches!(r, Err(Error::ProtectedReply)), "{r:?}");
    // Verschlüsseln ohne eigenen Schlüssel scheitert sicher.
    let r = send::compose_reaction(
        &acc(),
        draft("👍"),
        Protection {
            encrypt: true,
            sign: false,
        },
        true,
        &KeySet::default(),
    );
    assert!(r.is_err());
}

#[test]
fn x_ms_reactions_disallow_verbietet_reaktionen() {
    assert!(reactions::permitted(ORIGINAL));
    let verboten = b"From: bob@example.org\r\nMessage-ID: <f2@example.org>\r\nX-MS-Reactions: disallow\r\n\r\nText\r\n";
    assert!(!reactions::permitted(verboten));
    let ohne_id = b"From: bob@example.org\r\n\r\nText\r\n";
    assert!(!reactions::permitted(ohne_id));
    let ohne_absender = b"Message-ID: <f3@example.org>\r\n\r\nText\r\n";
    assert!(!reactions::permitted(ohne_absender));
}

#[test]
fn inhalt_einer_reaktion_streng_gepruefte() {
    for ok in ["👍", " 👍 ", "👍🏽", "❤️", "👨\u{200D}👩\u{200D}👧", "👍 🎉"]
    {
        assert!(reactions::clean(ok).is_some(), "{ok:?}");
    }
    assert_eq!(reactions::clean("👍   🎉").as_deref(), Some("👍 🎉"));
    for bad in [
        "",
        "   ",
        "ok",
        "1",
        "👍!",
        "👍\n👍",
        "\u{202E}👍",
        "\u{2066}👍",
        "\u{200B}",
        "\u{FE0F}",
        "\u{00AD}👍",
        "\u{0007}",
    ] {
        assert!(reactions::clean(bad).is_none(), "{bad:?}");
    }
    assert!(reactions::clean(&"👍".repeat(17)).is_none());
}

// ------------------------------------------------------------ Robustheit

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

const BAUSTEINE: &[&[u8]] = &[
    b"\r\n",
    b"Content-Disposition: reaction\r\n",
    b"In-Reply-To: <x@example.org>\r\n",
    b"--b\r\n",
    b"\xe2\x80\xae",
    b"\xe2\x80\x8d",
    b"\xef\xb8\x8f",
    b"\xf0\x9f\x91",
    b"\x00\xff",
    b"=?utf-8?B?8J+RjQ==?=",
];

/// Robustheit (Fuzzing mit begrenzten Eingaben, deterministisch): kein
/// Absturz, keine Endlosschleife; eine erkannte Reaktion ist immer gültig.
#[test]
fn robustheit_reaktionen() {
    let samen = [
        reaktion(
            "a@example.org",
            "<f1@example.org>",
            "Mon, 14 Dec 2026 10:00:00 +0000",
            "👍",
        ),
        reaktion_mehrteilig("a@example.org", "<f1@example.org>", "🎉"),
    ];
    let mut rng = Rng(0x9078_9078_1650_0001);
    let start = Instant::now();
    for i in 0..4000 {
        let mut v = samen[i % samen.len()].clone();
        for _ in 0..1 + rng.below(6) {
            match rng.below(3) {
                0 if !v.is_empty() => {
                    let j = rng.below(v.len());
                    v[j] = rng.next() as u8;
                }
                1 if !v.is_empty() => {
                    let j = rng.below(v.len());
                    let n = rng.below(v.len() - j).min(16);
                    v.drain(j..j + n);
                }
                _ => {
                    let j = rng.below(v.len() + 1);
                    let b = BAUSTEINE[rng.below(BAUSTEINE.len())];
                    v.splice(j..j, b.iter().copied());
                }
            }
        }
        if let Ok(s) = mime::summarize(&v)
            && let Some(r) = s.reaction
        {
            assert_eq!(
                reactions::clean(&r.emoji).as_deref(),
                Some(r.emoji.as_str())
            );
            assert!(r.emoji.len() <= reactions::MAX_BYTES);
            assert!(r.target.starts_with('<') && r.sender.contains('@'));
        }
        let _ = reactions::permitted(&v);
    }
    assert!(start.elapsed() < Duration::from_secs(60));
}

/// Eine Reaktionsmail wird als kurzer Text gelesen, nicht als Anhang.
#[test]
fn reaktionsmail_ist_text_kein_anhang() {
    let raw = reaktion(
        "carol@example.org",
        "<f1@example.org>",
        "Mon, 14 Dec 2026 10:00:00 +0000",
        "👍",
    );
    let s = mime::summarize(&raw).unwrap();
    assert!(!s.has_attachments);
    let v = mime::view(&raw).unwrap();
    assert!(v.attachments.is_empty(), "{:?}", v.attachments);
    assert_eq!(v.text.trim(), "👍");
}
