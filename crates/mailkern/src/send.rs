//! Schreiben und Senden.
//!
//! Ablauf (Konzept Kap. 5):
//! 1. Nachricht bauen und im Postausgang des Tresors ablegen (`queued`).
//! 2. Versand nur im entsperrten Zustand: Eintrag beanspruchen (`sending`),
//!    Verbindung und Anmeldung prüfen, dann senden.
//!    - Server bestätigt → `accepted`.
//!    - Server lehnt mit Antwortcode ab → `rejected` (sicher nicht versandt).
//!    - Abbruch nach Beginn der Übertragung (Netz, Zeit, Sperre) → `unclear`.
//!      Kein automatisches Neusenden; nur der Nutzer kann erneut senden.
//!    - Fehler vor der Übertragung (Verbindung, TLS, Anmeldung) → zurück auf
//!      `queued` mit Fehlermeldung.
//! 3. Nach `accepted` wird die Kopie in „Gesendet“ abgelegt (`sent_copy`).
//!    Schlägt das fehl, wird nur die Kopie später nachgeholt.
//!
//! Bcc-Empfänger stehen nur im Umschlag, nicht in der Nachricht. Verschlüsselt
//! erhält jeder Bcc-Empfänger eine eigene Nachricht (siehe [`compose`]).

use lettre::address::Envelope;
use lettre::message::header::{ContentTransferEncoding, ContentType};
use lettre::message::{Attachment, Mailbox, MessageBuilder, MultiPart, SinglePart};
use lettre::{Address, AsyncTransport};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

use sequoia_openpgp::Cert;

use crate::account::Account;
use crate::error::{Error, Result};
use crate::imap::ImapSession;
use crate::openpgp::keystore::{self, OwnKeys, RecipientKey};
use crate::openpgp::outgoing;
use crate::store::Db;
use crate::sync::imap_err;
use crate::tls::Trust;

pub const MAX_RECIPIENTS: usize = 100;
pub const MAX_SUBJECT_CHARS: usize = 500;
pub const MAX_BODY: usize = 5 * 1024 * 1024;
/// Höchstgröße aller Anhänge zusammen (Weiterleitung).
pub const MAX_ATTACHMENTS: usize = 20 * 1024 * 1024;

/// Entwurf aus der Oberfläche (fremde Eingabe an der Vertrauensgrenze).
#[derive(Clone, Debug, Default)]
pub struct Draft {
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub bcc: Vec<String>,
    pub subject: String,
    pub body: String,
    pub in_reply_to: Option<String>,
    pub references: Vec<String>,
    /// Kalenderteil (iTIP-Antwort), vom Kern erzeugt, nie aus der Oberfläche.
    pub calendar: Option<CalendarPart>,
    /// HTML aus dem Editor (fremde Eingabe). Wird im Kern bereinigt; die
    /// Textfassung entsteht dann aus dem bereinigten HTML und ersetzt `body`.
    pub html: Option<String>,
    /// Anhänge (beim Weiterleiten vom Kern aus der Originalnachricht geholt,
    /// nie aus der Oberfläche).
    pub attachments: Vec<crate::mime::Attachment>,
}

/// Kalenderteil einer Nachricht (`text/calendar`), z. B. Zu- oder Absage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CalendarPart {
    /// iTIP-Methode, z. B. `REPLY`.
    pub method: &'static str,
    pub data: String,
}

fn mailbox(s: &str) -> Result<Mailbox> {
    let s = s.trim();
    if s.is_empty() || s.chars().any(char::is_control) {
        return Err(Error::InvalidInput("Empfängeradresse ist ungültig"));
    }
    s.parse::<Mailbox>()
        .map_err(|_| Error::InvalidInput("Empfängeradresse ist ungültig"))
}

fn message_id_token(s: &str) -> Result<String> {
    let s = s.trim();
    let ok = s.starts_with('<')
        && s.ends_with('>')
        && s.len() <= 998
        && s.is_ascii()
        && !s.chars().any(|c| c.is_ascii_control() || c == ' ');
    if ok {
        Ok(s.to_owned())
    } else {
        Err(Error::InvalidInput("Bezug auf Nachricht ist ungültig"))
    }
}

fn sender_mailbox(account: &Account) -> Result<Mailbox> {
    format!("{} <{}>", account.name, account.email)
        .parse()
        .or_else(|_| account.email.parse())
        .map_err(|_| Error::InvalidInput("Absenderadresse ist ungültig"))
}

/// Gebaute Nachricht mit Umschlag.
#[derive(Clone, Debug)]
pub struct Outgoing {
    pub raw: Vec<u8>,
    pub env_from: String,
    pub env_to: Vec<String>,
    pub subject: String,
    /// Kopie in „Gesendet“ ablegen. Getrennte Bcc-Kopien werden nicht abgelegt.
    pub store_copy: bool,
}

/// Schutz einer Nachricht, wie in der Oberfläche gewählt.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Protection {
    pub encrypt: bool,
    pub sign: bool,
}

/// Geprüfter Entwurf.
struct Parsed {
    from: Mailbox,
    to: Vec<Mailbox>,
    cc: Vec<Mailbox>,
    bcc: Vec<Mailbox>,
    subject: String,
    in_reply_to: Option<String>,
    references: Vec<String>,
    body: String,
    calendar: Option<CalendarPart>,
    /// Bereinigtes HTML-Dokument für den `text/html`-Teil.
    html: Option<String>,
    attachments: Vec<crate::mime::Attachment>,
    /// Reaktion nach RFC 9078 (#165): einziger Teil mit
    /// `Content-Disposition: reaction`, Inhalt = `body`.
    reaction: bool,
}

/// Reaktion auf eine Nachricht (#165). Empfänger, Betreff und Bezüge
/// stammen vom Kern aus der Originalnachricht, das Emoji aus der Oberfläche
/// (nur [`crate::reactions::CHOICES`]).
#[derive(Clone, Debug, Default)]
pub struct ReactionDraft {
    pub to: Vec<String>,
    pub subject: String,
    pub in_reply_to: String,
    pub references: Vec<String>,
    pub emoji: String,
}

fn parse(account: &Account, d: &Draft) -> Result<Parsed> {
    parse_with(account, d, false)
}

fn parse_with(account: &Account, d: &Draft, allow_empty: bool) -> Result<Parsed> {
    let to: Vec<Mailbox> = d.to.iter().map(|s| mailbox(s)).collect::<Result<_>>()?;
    let cc: Vec<Mailbox> = d.cc.iter().map(|s| mailbox(s)).collect::<Result<_>>()?;
    let bcc: Vec<Mailbox> = d.bcc.iter().map(|s| mailbox(s)).collect::<Result<_>>()?;
    let count = to.len() + cc.len() + bcc.len();
    if count == 0 && !allow_empty {
        return Err(Error::InvalidInput("Mindestens ein Empfänger ist nötig"));
    }
    if count > MAX_RECIPIENTS {
        return Err(Error::InvalidInput("Zu viele Empfänger"));
    }
    let subject = d.subject.trim().to_owned();
    if subject.chars().count() > MAX_SUBJECT_CHARS || subject.chars().any(char::is_control) {
        return Err(Error::InvalidInput(
            "Betreff ist zu lang oder enthält Steuerzeichen",
        ));
    }
    if d.body.len() > MAX_BODY || d.calendar.as_ref().is_some_and(|c| c.data.len() > MAX_BODY) {
        return Err(Error::InvalidInput("Text ist zu lang"));
    }
    if d.attachments.iter().map(|a| a.data.len()).sum::<usize>() > MAX_ATTACHMENTS
        || d.attachments.len() > crate::mime::MAX_PARTS
    {
        return Err(Error::InvalidInput(
            "Anhänge sind zu groß (höchstens 20 MB)",
        ));
    }
    if !d.attachments.is_empty() && d.calendar.is_some() {
        return Err(Error::InvalidInput("Nachricht kann nicht erstellt werden"));
    }
    // HTML: verbindlich bereinigen; Textfassung aus dem bereinigten Inhalt.
    let (body, html) = match &d.html {
        Some(_) if d.calendar.is_some() => {
            return Err(Error::InvalidInput("Nachricht kann nicht erstellt werden"));
        }
        Some(h) => {
            let clean = crate::html::sanitize(h)?;
            (
                crate::html::to_text(&clean),
                Some(crate::html::document(&clean)),
            )
        }
        None => (d.body.replace("\r\n", "\n"), None),
    };
    let from = sender_mailbox(account)?;
    let in_reply_to = d.in_reply_to.as_deref().map(message_id_token).transpose()?;
    let references: Vec<String> = d
        .references
        .iter()
        .map(|r| message_id_token(r))
        .collect::<Result<_>>()?;
    Ok(Parsed {
        from,
        to,
        cc,
        bcc,
        subject,
        in_reply_to,
        references,
        // Zeilenenden vereinheitlichen.
        body,
        calendar: d.calendar.clone(),
        html,
        attachments: d.attachments.clone(),
        reaction: false,
    })
}

/// Prüft eine Reaktion: nur wählbare Emoji, genau eine Antwortadresse,
/// Bezug auf die Originalnachricht ist Pflicht.
fn parse_reaction(account: &Account, r: &ReactionDraft) -> Result<Parsed> {
    if !crate::reactions::is_choice(&r.emoji) {
        return Err(Error::InvalidInput("Diese Reaktion ist nicht möglich"));
    }
    if r.to.is_empty() || r.to.len() > 10 {
        return Err(Error::InvalidInput("Empfängeradresse ist ungültig"));
    }
    if r.in_reply_to.trim().is_empty() {
        return Err(Error::InvalidInput("Bezug auf Nachricht ist ungültig"));
    }
    let d = Draft {
        to: r.to.clone(),
        subject: r.subject.clone(),
        body: r.emoji.clone(),
        in_reply_to: Some(r.in_reply_to.clone()),
        references: r.references.clone(),
        ..Default::default()
    };
    let mut p = parse(account, &d)?;
    p.reaction = true;
    Ok(p)
}

/// Message-ID mit Zufallsteil und der Domain des Absenders. Verrät weder
/// Rechnernamen noch Uhrzeit.
fn new_message_id(from: &Mailbox) -> String {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("Zufallsquelle nicht verfügbar");
    let r: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("<{r}@{}>", from.email.domain())
}

/// Klartextnachricht (`text/plain`, quoted-printable). Bcc steht nur im Umschlag.
fn plain(p: &Parsed) -> Result<Vec<u8>> {
    plain_with(p, new_message_id(&p.from), false)
}

/// Wie [`plain`]; `draft`: Entwurf für den Server (Bcc bleibt als Kopfzeile
/// stehen, Empfänger dürfen fehlen).
fn plain_with(p: &Parsed, message_id: String, draft: bool) -> Result<Vec<u8>> {
    let mut b: MessageBuilder = lettre::Message::builder()
        .from(p.from.clone())
        .subject(p.subject.clone())
        .message_id(Some(message_id));
    if draft {
        b = b.keep_bcc();
        for m in &p.bcc {
            b = b.bcc(m.clone());
        }
    }
    for m in &p.to {
        b = b.to(m.clone());
    }
    for m in &p.cc {
        b = b.cc(m.clone());
    }
    if let Some(id) = &p.in_reply_to {
        b = b.in_reply_to(id.clone());
    }
    if !p.references.is_empty() {
        b = b.references(p.references.join(" "));
    }
    let env_to: Vec<Address> =
        p.to.iter()
            .chain(&p.cc)
            .chain(&p.bcc)
            .map(|m| m.email.clone())
            .collect();
    // Entwurf ohne Empfänger: Der Umschlag wird nie versendet.
    let env_to = if draft && env_to.is_empty() {
        vec![p.from.email.clone()]
    } else {
        env_to
    };
    let envelope = Envelope::new(Some(p.from.email.clone()), env_to)
        .map_err(|_| Error::InvalidInput("Empfängeradresse ist ungültig"))?;
    let b = b.envelope(envelope);
    let text_part = || {
        SinglePart::builder()
            .header(ContentType::TEXT_PLAIN)
            .header(ContentTransferEncoding::QuotedPrintable)
            .body(p.body.clone())
    };
    if p.reaction {
        // RFC 9078: ein Teil `text/plain; charset=utf-8` mit
        // `Content-Disposition: reaction`, Inhalt nur das Emoji.
        // Quoted-printable hält ihn 7 bit (PGP/MIME läuft unverändert).
        let msg = b
            .header(ContentType::TEXT_PLAIN)
            .header(ContentTransferEncoding::QuotedPrintable)
            .raw_header(lettre::message::header::HeaderValue::new(
                lettre::message::header::HeaderName::new_from_ascii_str("Content-Disposition"),
                "reaction".to_owned(),
            ))
            .body(format!("{}\r\n", p.body))
            .map_err(|_| Error::InvalidInput("Nachricht kann nicht erstellt werden"))?;
        return Ok(msg.formatted());
    }
    let built = match (&p.calendar, &p.html, p.attachments.is_empty()) {
        // Einladungsantwort: Text und Kalenderteil als Alternativen
        // (RFC 6047, wie gängige Kalenderprogramme sie erwarten).
        (Some(cal), _, _) => {
            let ct = ContentType::parse(&format!(
                "text/calendar; charset=utf-8; method={}",
                cal.method
            ))
            .map_err(|_| Error::InvalidInput("Nachricht kann nicht erstellt werden"))?;
            b.multipart(
                MultiPart::alternative().singlepart(text_part()).singlepart(
                    SinglePart::builder()
                        .header(ct)
                        .header(ContentTransferEncoding::QuotedPrintable)
                        .body(cal.data.clone()),
                ),
            )
        }
        // Nur Text ohne Anhänge: wie bisher ein einzelner Teil.
        (None, None, true) => b
            .header(ContentType::TEXT_PLAIN)
            .header(ContentTransferEncoding::QuotedPrintable)
            .body(p.body.clone()),
        // HTML-Nachricht: Textfassung und HTML als Alternativen; mit
        // Anhängen darum `multipart/mixed`. Alle Teile 7 bit
        // (quoted-printable bzw. Base64), damit Signatur und Verschlüsselung
        // (PGP/MIME) unverändert darüber laufen.
        (None, html, _) => {
            let main = match html {
                Some(h) => MultiPart::alternative().singlepart(text_part()).singlepart(
                    SinglePart::builder()
                        .header(ContentType::TEXT_HTML)
                        .header(ContentTransferEncoding::QuotedPrintable)
                        .body(h.clone()),
                ),
                None => MultiPart::mixed().singlepart(text_part()),
            };
            if p.attachments.is_empty() {
                b.multipart(main)
            } else {
                let mut mixed = if html.is_some() {
                    MultiPart::mixed().multipart(main)
                } else {
                    main
                };
                for a in &p.attachments {
                    let ct = ContentType::parse(&a.mime).unwrap_or_else(|_| {
                        ContentType::parse("application/octet-stream").expect("gültig")
                    });
                    let name = if a.name.is_empty() {
                        "Anhang".to_owned()
                    } else {
                        a.name.clone()
                    };
                    mixed = mixed.singlepart(Attachment::new(name).body(a.data.to_vec(), ct));
                }
                b.multipart(mixed)
            }
        }
    };
    let msg = built.map_err(|_| Error::InvalidInput("Nachricht kann nicht erstellt werden"))?;
    Ok(msg.formatted())
}

fn addr(m: &Mailbox) -> String {
    m.email.to_string()
}

/// Baut die unverschlüsselte, unsignierte Nachricht. Prüft alle Eingaben.
pub fn build(account: &Account, d: Draft) -> Result<Outgoing> {
    compose(account, d, Protection::default(), false, &KeySet::default()).map(|mut v| v.remove(0))
}

/// `Message-ID` für eine neue Entwurfsfassung.
pub fn draft_message_id(account: &Account) -> Result<String> {
    Ok(new_message_id(&sender_mailbox(account)?))
}

/// Entwurf für den IMAP-Entwurfsordner (#193). Mit `own` wird er nur für den
/// eigenen Schlüssel verschlüsselt (nie für Empfänger, nie versendet).
pub fn compose_server_draft(
    account: &Account,
    d: Draft,
    own: Option<&Cert>,
    message_id: &str,
    protect_subject: bool,
) -> Result<Vec<u8>> {
    let p = parse_with(account, &d, true)?;
    let full = plain_with(&p, message_id_token(message_id)?, true)?;
    match own {
        Some(own) => outgoing::encrypted(&full, std::slice::from_ref(own), None, protect_subject),
        None => Ok(full),
    }
}

/// Empfängeradressen (klein geschrieben) für die Schlüsselsuche. Ungültige
/// Eingaben werden übersprungen; `compose` lehnt sie später ab.
pub fn recipient_emails(addresses: &[String]) -> Vec<String> {
    let mut v: Vec<String> = addresses
        .iter()
        .take(MAX_RECIPIENTS)
        .filter_map(|s| mailbox(s).ok())
        .map(|m| addr(&m).to_lowercase())
        .collect();
    v.sort();
    v.dedup();
    v
}

/// Schlüsselstatus für die Oberfläche: eigene Schlüssel und je Empfänger.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyCheck {
    pub can_encrypt: bool,
    pub can_sign: bool,
    pub recipients: Vec<RecipientKey>,
}

/// Vom Kern ermittelte Schlüssel für einen Versand.
#[derive(Clone, Debug, Default)]
pub struct KeySet {
    pub own: OwnKeys,
    pub recipients: Vec<(RecipientKey, Option<Cert>)>,
    /// Autocrypt-Kopfzeile mit dem eigenen öffentlichen Schlüssel senden.
    pub autocrypt: bool,
    /// Betreff verschlüsselter Nachrichten außen durch `[...]` ersetzen
    /// (Einstellung des Kontos).
    pub protect_subject: bool,
}

impl KeySet {
    fn cert(&self, m: &Mailbox) -> Option<&Cert> {
        let e = addr(m).to_lowercase();
        self.recipients
            .iter()
            .find(|(r, _)| r.email == e)
            .and_then(|(_, c)| c.as_ref())
    }
}

/// Sucht eigene Schlüssel und Empfängerschlüssel im Tresor.
pub fn keyset(conn: &Connection, account: &str, emails: &[String], now: i64) -> Result<KeySet> {
    Ok(KeySet {
        own: keystore::own_keys(conn, account, now)?,
        recipients: emails
            .iter()
            .map(|e| keystore::recipient_key(conn, e, now))
            .collect::<Result<_>>()?,
        autocrypt: crate::openpgp::autocrypt::enabled(conn)?,
        protect_subject: crate::account::protect_subject(conn, account).unwrap_or(true),
    })
}

pub fn check_keys(
    conn: &Connection,
    account: &str,
    addresses: &[String],
    now: i64,
) -> Result<KeyCheck> {
    let ks = keyset(conn, account, &recipient_emails(addresses), now)?;
    Ok(KeyCheck {
        can_encrypt: ks.own.encrypt.is_some(),
        can_sign: ks.own.signer.is_some(),
        recipients: ks.recipients.into_iter().map(|(r, _)| r).collect(),
    })
}

fn with_own(mut certs: Vec<Cert>, own: &Cert) -> Vec<Cert> {
    certs.push(own.clone());
    let mut seen = std::collections::HashSet::new();
    certs.retain(|c| seen.insert(c.fingerprint()));
    certs
}

/// Baut die zu sendenden Nachrichten.
///
/// - Verschlüsselt: Jeder Empfänger inkl. Bcc braucht einen gültigen
///   Schlüssel, sonst wird nichts gebaut. Der eigene Schlüssel ist immer
///   Empfänger. Bcc-Empfänger erhalten je eine eigene Kopie, damit weder
///   Schlüsselkennung noch Signatur sie gegenüber To/Cc verrät.
/// - `protected_reply`: Antwort auf eine verschlüsselte Nachricht; nur
///   verschlüsselt zulässig.
pub fn compose(
    account: &Account,
    d: Draft,
    protection: Protection,
    protected_reply: bool,
    keys: &KeySet,
) -> Result<Vec<Outgoing>> {
    if protected_reply && !protection.encrypt {
        return Err(Error::ProtectedReply);
    }
    let p = parse(account, &d)?;
    compose_parsed(p, protection, keys)
}

/// Baut eine Reaktion (#165) mit denselben Schutzregeln wie eine Antwort:
/// Reaktionen auf verschlüsselte Nachrichten nur verschlüsselt.
pub fn compose_reaction(
    account: &Account,
    r: ReactionDraft,
    protection: Protection,
    protected_reply: bool,
    keys: &KeySet,
) -> Result<Vec<Outgoing>> {
    if protected_reply && !protection.encrypt {
        return Err(Error::ProtectedReply);
    }
    let p = parse_reaction(account, &r)?;
    compose_parsed(p, protection, keys)
}

fn compose_parsed(p: Parsed, protection: Protection, keys: &KeySet) -> Result<Vec<Outgoing>> {
    let full = plain(&p)?;
    let env_from = addr(&p.from);
    let subject = p.subject.clone();
    // Autocrypt: eigener öffentlicher Schlüssel in den äußeren Kopfzeilen.
    let autocrypt = match (&keys.own.encrypt, keys.autocrypt) {
        (Some(own), true) => Some(crate::openpgp::autocrypt::header_value(
            &env_from.to_lowercase(),
            own,
        )?),
        _ => None,
    };
    let one = |raw: Vec<u8>, env_to: Vec<String>, store_copy: bool| Outgoing {
        raw: match &autocrypt {
            Some(v) => crate::openpgp::autocrypt::prepend(raw, v),
            None => raw,
        },
        env_from: env_from.clone(),
        env_to,
        subject: subject.clone(),
        store_copy,
    };

    if !protection.encrypt {
        let all: Vec<String> = p.to.iter().chain(&p.cc).chain(&p.bcc).map(addr).collect();
        let raw = if protection.sign {
            let signer = keys.own.signer.as_ref().ok_or(Error::NoOwnKey)?;
            outgoing::signed(&full, signer)?
        } else {
            full
        };
        return Ok(vec![one(raw, all, true)]);
    }

    let own = keys.own.encrypt.as_ref().ok_or(Error::NoOwnKey)?;
    let signer = if protection.sign {
        Some(keys.own.signer.as_ref().ok_or(Error::NoOwnKey)?)
    } else {
        None
    };
    let missing: Vec<String> =
        p.to.iter()
            .chain(&p.cc)
            .chain(&p.bcc)
            .filter(|m| keys.cert(m).is_none())
            .map(addr)
            .collect();
    if !missing.is_empty() {
        return Err(Error::RecipientKeys(missing.join(", ")));
    }
    let cert = |m: &Mailbox| keys.cert(m).cloned().ok_or(Error::RecipientKey);

    let visible: Vec<&Mailbox> = p.to.iter().chain(&p.cc).collect();
    let mut out = Vec::new();
    if !visible.is_empty() {
        let certs = with_own(visible.iter().map(|m| cert(m)).collect::<Result<_>>()?, own);
        let raw = outgoing::encrypted(&full, &certs, signer, keys.protect_subject)?;
        out.push(one(raw, visible.iter().map(|m| addr(m)).collect(), true));
    }
    for (i, m) in p.bcc.iter().enumerate() {
        let certs = with_own(vec![cert(m)?], own);
        let raw = outgoing::encrypted(&full, &certs, signer, keys.protect_subject)?;
        // Ohne sichtbare Empfänger wird die erste Bcc-Kopie abgelegt.
        out.push(one(raw, vec![addr(m)], visible.is_empty() && i == 0));
    }
    Ok(out)
}

// ------------------------------------------------ Automatisch verschlüsseln

const AUTO_ENCRYPT: &str = "auto_encrypt";

/// Einstellung „Automatisch verschlüsseln, wenn Schlüssel vorhanden“
/// (Standard: an). Aus: Das Schreibfenster schlägt Verschlüsseln nicht von
/// selbst vor; Antworten und Weiterleitungen verschlüsselter Nachrichten
/// bleiben trotzdem nur verschlüsselt sendbar.
pub fn auto_encrypt(conn: &Connection) -> Result<bool> {
    Ok(conn
        .query_row(
            "SELECT value FROM settings WHERE key = ?1",
            [AUTO_ENCRYPT],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .is_none_or(|v| v != "0"))
}

pub fn set_auto_encrypt(conn: &Connection, on: bool) -> Result<()> {
    conn.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2)
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        params![AUTO_ENCRYPT, if on { "1" } else { "0" }],
    )?;
    Ok(())
}

// --------------------------------------------------------------- Postausgang

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    Queued,
    Sending,
    Accepted,
    Unclear,
    Rejected,
}

impl Status {
    fn as_str(self) -> &'static str {
        match self {
            Status::Queued => "queued",
            Status::Sending => "sending",
            Status::Accepted => "accepted",
            Status::Unclear => "unclear",
            Status::Rejected => "rejected",
        }
    }
    fn parse(s: &str) -> Status {
        match s {
            "queued" => Status::Queued,
            "sending" => Status::Sending,
            "accepted" => Status::Accepted,
            "rejected" => Status::Rejected,
            _ => Status::Unclear,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OutboxItem {
    pub id: i64,
    pub subject: String,
    pub recipients: usize,
    pub status: Status,
    pub sent_copy: bool,
    pub error: Option<String>,
    pub created: i64,
}

pub fn enqueue(conn: &Connection, account: &str, o: &Outgoing) -> Result<i64> {
    conn.execute(
        "INSERT INTO outbox (account_id, raw, env_from, env_to, subject, status, sent_copy)
         VALUES (?1, ?2, ?3, ?4, ?5, 'queued', ?6)",
        params![
            account,
            o.raw,
            o.env_from,
            o.env_to.join("\n"),
            o.subject,
            !o.store_copy
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

/// Legt alle Teile eines Versands gemeinsam ab (alles oder nichts).
pub fn enqueue_all(conn: &Connection, account: &str, items: &[Outgoing]) -> Result<Vec<i64>> {
    enqueue_draft(conn, account, items, None)
}

/// Wie [`enqueue_all`]; entfernt zusätzlich den gesendeten Entwurf in
/// derselben Transaktion. So gibt es nie Entwurf und Postausgang doppelt
/// oder keines von beiden.
pub fn enqueue_draft(
    conn: &Connection,
    account: &str,
    items: &[Outgoing],
    draft: Option<i64>,
) -> Result<Vec<i64>> {
    enqueue_with_draft(conn, account, items, draft.map(|d| (account, d)), None)
}

/// Markierung der Originalnachricht nach dem Versand (#152).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    /// Antwort: `\Answered`.
    Answered,
    /// Weiterleitung: `$Forwarded` (RFC 5788).
    Forwarded,
}

impl Mark {
    pub fn flag(self) -> &'static str {
        match self {
            Mark::Answered => "\\Answered",
            Mark::Forwarded => "$Forwarded",
        }
    }
}

/// Nach Annahme durch den Server: Originalnachricht als beantwortet bzw.
/// weitergeleitet markieren. Gibt das Konto der Originalnachricht zurück
/// (dort geht die Markierung beim nächsten Abgleich an den Server).
pub fn apply_mark(conn: &Connection, account: &str, id: i64) -> Result<Option<String>> {
    let m: Option<(Option<i64>, Option<String>)> = conn
        .query_row(
            "SELECT mark_message, mark_flag FROM outbox
             WHERE id = ?1 AND account_id = ?2 AND status = 'accepted'",
            params![id, account],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((Some(mid), Some(flag))) = m else {
        return Ok(None);
    };
    crate::store::mark_flag(conn, mid, &flag)
}

/// Wie `enqueue_draft`, der Entwurf darf aber zu einem anderen Konto
/// gehören (#152: gesendet über das Konto der gewählten Absenderadresse,
/// der Entwurf liegt im Konto des Schreibfensters).
pub fn enqueue_with_draft(
    conn: &Connection,
    account: &str,
    items: &[Outgoing],
    draft: Option<(&str, i64)>,
    mark: Option<(i64, Mark)>,
) -> Result<Vec<i64>> {
    let tx = conn.unchecked_transaction()?;
    let ids = items
        .iter()
        .map(|o| enqueue(&tx, account, o))
        .collect::<Result<Vec<_>>>()?;
    if let Some((mid, m)) = mark {
        for id in &ids {
            tx.execute(
                "UPDATE outbox SET mark_message = ?2, mark_flag = ?3 WHERE id = ?1",
                params![id, mid, m.flag()],
            )?;
        }
    }
    if let Some((home, d)) = draft {
        crate::drafts::delete(&tx, home, d)?;
    }
    tx.commit()?;
    Ok(ids)
}

/// Alle Sendeaufträge des Kontos (auch erledigte).
pub fn list(conn: &Connection, account: &str) -> Result<Vec<OutboxItem>> {
    list_where(conn, account, "")
}

/// Sendeaufträge für den Postausgang: ohne erledigte (vom Server
/// angenommen und in „Gesendet“ abgelegt). Unklare und abgelehnte bleiben
/// sichtbar, bis der Nutzer entscheidet.
pub fn list_open(conn: &Connection, account: &str) -> Result<Vec<OutboxItem>> {
    list_where(
        conn,
        account,
        " AND NOT (status = 'accepted' AND sent_copy = 1)",
    )
}

fn list_where(conn: &Connection, account: &str, extra: &'static str) -> Result<Vec<OutboxItem>> {
    let mut st = conn.prepare(&format!(
        "SELECT id, subject, env_to, status, sent_copy, error, created FROM outbox
         WHERE account_id = ?1{extra} ORDER BY created DESC, id DESC"
    ))?;
    let rows = st.query_map([account], |r| {
        let to: String = r.get(2)?;
        let status: String = r.get(3)?;
        Ok(OutboxItem {
            id: r.get(0)?,
            subject: r.get(1)?,
            recipients: to.lines().count(),
            status: Status::parse(&status),
            sent_copy: r.get(4)?,
            error: r.get(5)?,
            created: r.get(6)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn set_status(
    conn: &Connection,
    account: &str,
    id: i64,
    s: Status,
    error: Option<&str>,
) -> Result<()> {
    conn.execute(
        "UPDATE outbox SET status = ?3, error = ?4, updated = unixepoch() WHERE id = ?1 AND account_id = ?2",
        params![id, account, s.as_str(), error],
    )?;
    Ok(())
}

/// Beanspruchter Eintrag: Rohnachricht, Umschlag-Absender, Empfänger.
type Claimed = (Vec<u8>, String, Vec<String>);

/// Beansprucht einen wartenden Eintrag. Nur `queued` wird gesendet; ein
/// unklarer Versand wird nie automatisch wiederholt.
fn claim(conn: &Connection, account: &str, id: i64) -> Result<Option<Claimed>> {
    let n = conn.execute(
        "UPDATE outbox SET status = 'sending', updated = unixepoch()
         WHERE id = ?1 AND account_id = ?2 AND status = 'queued'",
        params![id, account],
    )?;
    if n == 0 {
        return Ok(None);
    }
    let row = conn
        .query_row(
            "SELECT raw, env_from, env_to FROM outbox WHERE id = ?1 AND account_id = ?2",
            params![id, account],
            |r| {
                Ok((
                    r.get::<_, Vec<u8>>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            },
        )
        .optional()?;
    Ok(row.map(|(raw, from, to)| (raw, from, to.lines().map(str::to_owned).collect())))
}

/// Nach einem Neustart oder einer Sperre: Was mitten im Versand stand, ist
/// unklar. Gibt die Anzahl der betroffenen Einträge zurück.
pub fn recover_interrupted(conn: &Connection) -> Result<usize> {
    Ok(conn.execute(
        "UPDATE outbox SET status = 'unclear',
                error = 'Versand wurde unterbrochen. Bitte im Ordner „Gesendet“ oder beim Empfänger prüfen.',
                updated = unixepoch()
         WHERE status = 'sending'",
        [],
    )?)
}

/// Erneut senden nach ausdrücklicher Bestätigung (unklar oder abgelehnt).
pub fn requeue(conn: &Connection, account: &str, id: i64) -> Result<()> {
    let n = conn.execute(
        "UPDATE outbox SET status = 'queued', error = NULL, updated = unixepoch()
         WHERE id = ?1 AND account_id = ?2 AND status IN ('unclear', 'rejected')",
        params![id, account],
    )?;
    if n == 0 {
        return Err(Error::NotFound);
    }
    Ok(())
}

/// Verwerfen. Ein Eintrag im Versand kann nicht verworfen werden.
pub fn discard(conn: &Connection, account: &str, id: i64) -> Result<()> {
    let n = conn.execute(
        "DELETE FROM outbox WHERE id = ?1 AND account_id = ?2 AND status <> 'sending'",
        params![id, account],
    )?;
    if n == 0 {
        return Err(Error::NotFound);
    }
    Ok(())
}

/// Wartende Einträge eines Kontos.
pub fn queued(conn: &Connection, account: &str) -> Result<Vec<i64>> {
    let mut st = conn
        .prepare("SELECT id FROM outbox WHERE account_id = ?1 AND status = 'queued' ORDER BY id")?;
    let rows = st.query_map([account], |r| r.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Angenommene Einträge ohne Kopie in „Gesendet“.
pub fn missing_copies(conn: &Connection, account: &str) -> Result<Vec<(i64, Vec<u8>)>> {
    let mut st = conn.prepare(
        "SELECT id, raw FROM outbox WHERE account_id = ?1 AND status = 'accepted' AND sent_copy = 0 ORDER BY id",
    )?;
    let rows = st.query_map([account], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn mark_copied(conn: &Connection, account: &str, id: i64) -> Result<()> {
    conn.execute(
        "UPDATE outbox SET sent_copy = 1, updated = unixepoch() WHERE id = ?1 AND account_id = ?2",
        params![id, account],
    )?;
    Ok(())
}

fn sent_folder(conn: &Connection, account: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT name FROM folders WHERE account_id = ?1 AND special_use = 'sent' AND selectable = 1 LIMIT 1",
            [account],
            |r| r.get(0),
        )
        .optional()?)
}

// --------------------------------------------------------------- Versand

/// Sendet einen wartenden Eintrag. Gibt den neuen Status zurück.
pub async fn deliver<D: Db>(
    db: &D,
    account: &Account,
    smtp_password: &str,
    trust: &Trust,
    id: i64,
) -> Result<Status> {
    let Some((raw, from, to)) = db.run(|c| claim(c, &account.id, id))? else {
        return Err(Error::NotFound);
    };
    let transport =
        crate::smtp::transport(&account.smtp, &account.username, smtp_password, trust).await?;

    // Vor der Übertragung: Fehler hier bedeuten sicher „nicht gesendet“.
    if let Err(e) = transport.test_connection().await {
        let err = crate::smtp::classify(&e).to_string();
        db.run(|c| set_status(c, &account.id, id, Status::Queued, Some(&err)))?;
        return Ok(Status::Queued);
    }

    let parse = |s: &str| s.parse::<Address>().map_err(|_| Error::Protocol);
    let envelope = Envelope::new(
        Some(parse(&from)?),
        to.iter().map(|t| parse(t)).collect::<Result<_>>()?,
    )
    .map_err(|_| Error::Protocol)?;

    let (status, err) = match transport.send_raw(&envelope, &raw).await {
        Ok(_) => (Status::Accepted, None),
        Err(e) if e.is_permanent() || e.is_transient() => (
            Status::Rejected,
            Some(format!("Der Server hat die Nachricht abgelehnt ({}).", e.status().map(|c| c.to_string()).unwrap_or_default())),
        ),
        Err(_) => (
            Status::Unclear,
            Some("Versandstatus unklar: Die Verbindung brach während der Übertragung ab. Bitte prüfen, bevor erneut gesendet wird.".to_owned()),
        ),
    };
    db.run(|c| set_status(c, &account.id, id, status, err.as_deref()))?;
    if status == Status::Accepted {
        // Bestmöglich: Die Nachricht ist gesendet, auch wenn die Markierung
        // nicht gesetzt werden kann (z. B. Original inzwischen gelöscht).
        let _ = db.run(|c| apply_mark(c, &account.id, id));
    }
    Ok(status)
}

/// Legt fehlende Kopien in „Gesendet“ ab. Gibt die Anzahl abgelegter Kopien
/// zurück. Ohne Ordner „Gesendet“ bleibt die Kopie im Postausgang.
pub async fn store_sent_copies<D: Db>(
    db: &D,
    session: &mut ImapSession,
    account: &str,
) -> Result<usize> {
    let Some(folder) = db.run(|c| sent_folder(c, account))? else {
        return Ok(0);
    };
    let pending = db.run(|c| missing_copies(c, account))?;
    let mut n = 0;
    for (id, raw) in pending {
        session
            .append(&folder, Some("(\\Seen)"), None, &raw)
            .await
            .map_err(imap_err)?;
        db.run(|c| mark_copied(c, account, id))?;
        n += 1;
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::{Security, Server};

    fn konto() -> Account {
        let s = |h: &str| Server {
            host: h.into(),
            port: 465,
            security: Security::Tls,
        };
        Account {
            id: "a".into(),
            name: "Alice Beispiel".into(),
            email: "alice@example.org".into(),
            username: "alice".into(),
            imap: s("imap.example.org"),
            smtp: s("smtp.example.org"),
        }
    }

    fn entwurf() -> Draft {
        Draft {
            to: vec!["Bob <bob@example.org>".into()],
            cc: vec!["carol@example.org".into()],
            bcc: vec!["geheim@example.org".into()],
            subject: "Hallo".into(),
            body: "Text".into(),
            ..Default::default()
        }
    }

    #[test]
    fn bcc_nur_im_umschlag() {
        let o = build(&konto(), entwurf()).unwrap();
        let raw = String::from_utf8(o.raw).unwrap();
        assert!(
            !raw.contains("geheim@example.org"),
            "Bcc darf nicht in der Nachricht stehen"
        );
        assert!(!raw.to_ascii_lowercase().contains("\nbcc:"));
        assert!(o.env_to.contains(&"geheim@example.org".to_string()));
        assert_eq!(o.env_to.len(), 3);
        assert_eq!(o.env_from, "alice@example.org");
    }

    #[test]
    fn kopfzeilen_injektion_abgelehnt() {
        let mut d = entwurf();
        d.subject = "Hallo\r\nBcc: boese@example.org".into();
        assert!(build(&konto(), d).is_err());
        let mut d = entwurf();
        d.to = vec!["bob@example.org\r\nBcc: boese@example.org".into()];
        assert!(build(&konto(), d).is_err());
        let mut d = entwurf();
        d.in_reply_to = Some("<a@b>\r\nBcc: x@example.org".into());
        assert!(build(&konto(), d).is_err());
    }

    #[test]
    fn grenzen() {
        let mut d = entwurf();
        d.to.clear();
        d.cc.clear();
        d.bcc.clear();
        assert!(build(&konto(), d).is_err(), "ohne Empfänger");
        let mut d = entwurf();
        d.to = (0..=MAX_RECIPIENTS)
            .map(|i| format!("p{i}@example.org"))
            .collect();
        assert!(build(&konto(), d).is_err(), "zu viele Empfänger");
        let mut d = entwurf();
        d.body = "x".repeat(MAX_BODY + 1);
        assert!(build(&konto(), d).is_err(), "zu langer Text");
        let mut d = entwurf();
        d.to = vec!["keine-adresse".into()];
        assert!(build(&konto(), d).is_err());
    }

    #[test]
    fn antwortbezug() {
        let mut d = entwurf();
        d.in_reply_to = Some("<1@example.org>".into());
        d.references = vec!["<0@example.org>".into(), "<1@example.org>".into()];
        let raw = String::from_utf8(build(&konto(), d).unwrap().raw).unwrap();
        assert!(raw.contains("In-Reply-To: <1@example.org>"));
        assert!(raw.contains("<0@example.org> <1@example.org>"));
    }
}
