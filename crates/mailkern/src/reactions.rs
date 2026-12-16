//! Reaktionen auf Nachrichten (#165), wie in Outlook: ein Emoji als kurze
//! Antwort an den Absender.
//!
//! Format: RFC 9078 („Reaction: Indicating Summary Reaction to a Message“).
//! Eine Reaktion ist eine Antwort (`In-Reply-To` auf die Originalnachricht)
//! mit einem Teil `Content-Type: text/plain; charset=utf-8` und
//! `Content-Disposition: reaction`, der nur Emoji enthält. Outlook schickt
//! Reaktionen an Absender außerhalb von Exchange Online ebenfalls als eigene
//! Mail; native Exchange-Reaktionen laufen nicht über IMAP/SMTP.
//!
//! Vertrauensgrenzen:
//! - Senden: Die Oberfläche wählt nur aus [`CHOICES`]; der Kern lehnt alles
//!   andere ab. Empfänger, Bezüge und Schutz bestimmt der Kern aus der
//!   Originalnachricht (wie bei jeder Antwort).
//! - Empfangen: Der Reaktionsteil ist fremde Eingabe. Angenommen wird nur
//!   eine kurze Zeile ohne Buchstaben, Ziffern, Steuer- und Bidi-Zeichen
//!   ([`clean`]); sonst bleibt die Nachricht eine gewöhnliche Mail. Die
//!   Reaktion steuert nichts außer ihrer Anzeige an der Originalnachricht.
//! - Verschlüsselt eingehende Reaktionen werden nicht ausgewertet (der Inhalt
//!   wird erst beim Lesen entschlüsselt). Eigene Reaktionen werden nach der
//!   Annahme durch den SMTP-Server vermerkt, auch verschlüsselte.
//! - `x-ms-reactions: disallow` in der Originalnachricht verbietet eine
//!   Reaktion (wie in Outlook).

use mail_parser::{Message, MimeHeaders, PartType};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

use crate::error::{Error, Result};

/// Wählbare Reaktionen (wie Outlook): Emoji und Bezeichnung für Screenreader.
pub const CHOICES: [(&str, &str); 6] = [
    ("👍", "Gefällt mir"),
    ("❤️", "Herz"),
    ("🎉", "Feiern"),
    ("😆", "Lachen"),
    ("😮", "Überrascht"),
    ("😢", "Traurig"),
];

/// Höchstlänge einer empfangenen Reaktion in Bytes (RFC 9078: eine Zeile).
pub const MAX_BYTES: usize = 64;
/// Höchstzahl angezeigter Reaktionen je Nachricht.
pub const MAX_SHOWN: usize = 200;

/// Gehört `s` zu den wählbaren Reaktionen?
pub fn is_choice(s: &str) -> bool {
    CHOICES.iter().any(|(e, _)| *e == s)
}

/// Zeichen, die in Emoji-Folgen vorkommen, aber unsichtbar sind
/// (Verbinder, Varianten-Auswahl, Hautton über eigene Zeichen).
fn emoji_joiner(c: char) -> bool {
    matches!(c, '\u{200D}' | '\u{FE0E}' | '\u{FE0F}' | '\u{20E3}')
}

/// Prüft den Inhalt eines empfangenen Reaktionsteils. Angenommen wird eine
/// Zeile aus höchstens [`MAX_BYTES`] Bytes, die nur aus Emoji-Zeichen und
/// Leerzeichen besteht: keine ASCII-Buchstaben/-Ziffern/-Satzzeichen, keine
/// Steuer-, Format- oder Bidi-Zeichen (außer den Emoji-Verbindern). Gibt die
/// bereinigte Reaktion zurück (Leerraum vereinheitlicht).
pub fn clean(text: &str) -> Option<String> {
    let t = text.trim_matches(|c: char| c.is_whitespace());
    if t.is_empty() || t.len() > MAX_BYTES || t.contains(['\r', '\n']) {
        return None;
    }
    let ok = t.chars().all(|c| {
        c == ' '
            || c == '\t'
            || emoji_joiner(c)
            || (!c.is_ascii()
                && !c.is_control()
                && !c.is_whitespace()
                && !crate::mime::is_bidi_control(c)
                && !is_format(c))
    });
    if !ok {
        return None;
    }
    let s = t.split_whitespace().collect::<Vec<_>>().join(" ");
    // Mindestens ein sichtbares Zeichen (nicht nur Verbinder).
    s.chars().any(|c| c != ' ' && !emoji_joiner(c)).then_some(s)
}

/// Unsichtbare Formatzeichen (Unicode-Kategorie Cf), soweit sie zum
/// Verschleiern taugen: Nullbreiten, Worttrenner, Füllzeichen.
fn is_format(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{034F}'
            | '\u{115F}'
            | '\u{1160}'
            | '\u{17B4}'
            | '\u{17B5}'
            | '\u{180B}'..='\u{180F}'
            | '\u{200B}'
            | '\u{200C}'
            | '\u{2060}'..='\u{2064}'
            | '\u{206A}'..='\u{206F}'
            | '\u{3164}'
            | '\u{FEFF}'
            | '\u{FFA0}'
            | '\u{FFF0}'..='\u{FFFB}'
    )
}

/// Empfangene Reaktion (aus der Rohnachricht).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Incoming {
    /// Message-ID der Originalnachricht, mit spitzen Klammern.
    pub target: String,
    /// Absenderadresse (klein geschrieben).
    pub sender: String,
    pub emoji: String,
}

fn is_reaction_part(p: &mail_parser::MessagePart<'_>) -> bool {
    p.content_disposition()
        .is_some_and(|d| d.ctype().eq_ignore_ascii_case("reaction"))
        && p.content_type().is_some_and(|ct| {
            ct.ctype().eq_ignore_ascii_case("text")
                && ct
                    .subtype()
                    .is_some_and(|s| s.eq_ignore_ascii_case("plain"))
        })
}

/// Erkennt eine Reaktion nach RFC 9078, Abschnitt 4: Bezug über
/// `In-Reply-To` (genau eine Message-ID) und ein Reaktionsteil auf oberster
/// Ebene oder direkt in einem Multipart der obersten Ebene.
pub(crate) fn incoming(m: &Message<'_>) -> Option<Incoming> {
    let target = match m.in_reply_to() {
        mail_parser::HeaderValue::Text(t) => crate::mime::msg_id(t)?,
        mail_parser::HeaderValue::TextList(l) if l.len() == 1 => crate::mime::msg_id(&l[0])?,
        _ => return None,
    };
    let from = m.from()?;
    if from.iter().count() != 1 {
        return None;
    }
    let sender = from.first()?.address()?;
    let sender = crate::mime::clean_header(sender).to_lowercase();
    if !sender.contains('@') || sender.len() > 254 {
        return None;
    }
    let root = m.root_part();
    let candidates: Vec<&mail_parser::MessagePart<'_>> = match &root.body {
        PartType::Multipart(ids) => ids
            .iter()
            .take(crate::mime::MAX_PARTS)
            .filter_map(|&i| m.parts.get(i as usize))
            .collect(),
        _ => vec![root],
    };
    let part = candidates.into_iter().find(|p| is_reaction_part(p))?;
    let text = part.text_contents()?;
    if text.len() > 4 * MAX_BYTES {
        return None;
    }
    let emoji = clean(text)?;
    Some(Incoming {
        target,
        sender,
        emoji,
    })
}

/// Darf auf diese Nachricht reagiert werden? Nötig sind eine Message-ID und
/// eine Antwortadresse; `x-ms-reactions: disallow` verbietet es.
pub fn permitted(raw: &[u8]) -> bool {
    let Ok(m) = crate::mime::parse(raw) else {
        return false;
    };
    let disallowed = m
        .header_raw("x-ms-reactions")
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("disallow"));
    let has_id = m.message_id().and_then(crate::mime::msg_id).is_some();
    let has_addr = m.reply_to().or_else(|| m.from()).is_some_and(|a| {
        a.iter()
            .any(|x| x.address().is_some_and(|e| e.contains('@')))
    });
    !disallowed && has_id && has_addr
}

// ------------------------------------------------------------- Speicher

/// Empfangene Reaktion speichern (beim Abgleich, in derselben Transaktion
/// wie die Nachricht). `message` ist die Reaktionsnachricht; wird sie
/// gelöscht, verschwindet die Reaktion mit ihr.
pub(crate) fn record_incoming(
    conn: &Connection,
    account: &str,
    message: i64,
    r: &Incoming,
    date: Option<i64>,
) -> Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO reactions (account_id, target, sender, emoji, date, message)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![account, r.target, r.sender, r.emoji, date, message],
    )?;
    Ok(())
}

/// Sendeauftrag als Reaktion kennzeichnen (Ziel und Emoji), damit sie nach
/// der Annahme vermerkt und bis dahin als „wird gesendet“ gezeigt wird.
pub fn tag_outbox(conn: &Connection, ids: &[i64], target: &str, emoji: &str) -> Result<()> {
    if !is_choice(emoji) {
        return Err(Error::InvalidInput("Diese Reaktion ist nicht möglich"));
    }
    for id in ids {
        conn.execute(
            "UPDATE outbox SET reaction = ?2, reaction_target = ?3 WHERE id = ?1",
            params![id, emoji, target],
        )?;
    }
    Ok(())
}

/// Nach Annahme durch den Server: eigene Reaktion vermerken (auch wenn die
/// Kopie in „Gesendet“ verschlüsselt ist). Gibt `true` zurück, wenn der
/// Auftrag eine Reaktion war.
pub fn apply_accepted(conn: &Connection, account: &str, id: i64) -> Result<bool> {
    let row: Option<(Option<String>, Option<String>, String)> = conn
        .query_row(
            "SELECT o.reaction, o.reaction_target, a.email FROM outbox o
             JOIN accounts a ON a.id = o.account_id
             WHERE o.id = ?1 AND o.account_id = ?2 AND o.status = 'accepted'",
            params![id, account],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((Some(emoji), Some(target), email)) = row else {
        return Ok(false);
    };
    conn.execute(
        "INSERT INTO reactions (account_id, target, sender, emoji, date, message)
         VALUES (?1, ?2, ?3, ?4, strftime('%s','now'), NULL)",
        params![account, target, email.to_lowercase(), emoji],
    )?;
    Ok(true)
}

/// Eine Reaktion für die Anzeige.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Reaction {
    pub emoji: String,
    /// Anzeigename und Adresse („Name <adresse>“) bzw. nur die Adresse.
    pub from: String,
    /// Eigene Reaktion (Kontoadresse oder Alias).
    pub own: bool,
    /// Eigene Reaktion, noch nicht vom Server angenommen.
    pub pending: bool,
    pub date: Option<i64>,
}

/// Reaktionen einer Nachricht und ob reagiert werden darf.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Reactions {
    pub allowed: bool,
    pub items: Vec<Reaction>,
}

/// Reaktionen auf die Nachricht `message` des Kontos: je Absender die
/// neueste, eigene noch nicht angenommene als „wird gesendet“.
pub fn list(conn: &Connection, account: &str, message: i64) -> Result<Vec<Reaction>> {
    let mid: Option<Option<String>> = conn
        .query_row(
            "SELECT message_id FROM messages WHERE id = ?1 AND account_id = ?2",
            params![message, account],
            |r| r.get(0),
        )
        .optional()?;
    let mid = mid.ok_or(Error::NotFound)?;
    let Some(target) = mid.as_deref().and_then(crate::mime::msg_id) else {
        return Ok(Vec::new());
    };
    let mut own: Vec<String> = conn
        .prepare("SELECT lower(email) FROM accounts WHERE id = ?1")?
        .query_map(params![account], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    own.extend(
        conn.prepare("SELECT lower(email) FROM account_aliases WHERE account_id = ?1")?
            .query_map(params![account], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?,
    );
    // Neueste je Absender: nach Datum, bei Gleichstand die zuletzt
    // gespeicherte.
    let rows: Vec<(String, String, Option<i64>, Option<String>)> = conn
        .prepare(
            "SELECT r.sender, r.emoji, r.date, m.from_addr FROM reactions r
             LEFT JOIN messages m ON m.id = r.message
             WHERE r.account_id = ?1 AND r.target = ?2
             ORDER BY coalesce(r.date, 0) DESC, r.id DESC",
        )?
        .query_map(params![account, target], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    // Eigene, noch nicht angenommene Reaktion (Postausgang) zuerst: Sie
    // ersetzt eine frühere eigene.
    let pending: Option<String> = conn
        .query_row(
            "SELECT reaction FROM outbox WHERE account_id = ?1 AND reaction_target = ?2
             AND status IN ('queued', 'sending') ORDER BY id DESC LIMIT 1",
            params![account, target],
            |r| r.get(0),
        )
        .optional()?;
    let me = own.first().cloned().unwrap_or_default();
    if let Some(emoji) = pending {
        for o in &own {
            seen.insert(o.clone());
        }
        out.push(Reaction {
            emoji,
            from: me.clone(),
            own: true,
            pending: true,
            date: None,
        });
    }
    for (sender, emoji, date, from) in rows {
        if out.len() >= MAX_SHOWN || !seen.insert(sender.clone()) {
            continue;
        }
        let is_own = own.contains(&sender);
        if is_own {
            // Eine eigene Reaktion gilt für alle eigenen Adressen.
            for o in &own {
                seen.insert(o.clone());
            }
        }
        out.push(Reaction {
            emoji,
            from: from.filter(|f| !f.is_empty()).unwrap_or(sender),
            own: is_own,
            pending: false,
            date,
        });
    }
    Ok(out)
}

/// Legt eine Reaktion im Postausgang ab und kennzeichnet die Aufträge in
/// derselben Transaktion (vor dem Versand; sonst könnte die Annahme vor der
/// Kennzeichnung eintreffen und die eigene Reaktion fehlen).
///
/// `original` ist die lokale Nummer der Nachricht, auf die reagiert wird:
/// Wie bei einer Antwort wird sie nach der Annahme als beantwortet
/// markiert (`\Answered`, Pfeil in der Liste; #167).
pub fn enqueue(
    conn: &Connection,
    account: &str,
    items: &[crate::send::Outgoing],
    target: &str,
    emoji: &str,
    original: i64,
) -> Result<Vec<i64>> {
    let tx = conn.unchecked_transaction()?;
    let ids = items
        .iter()
        .map(|o| crate::send::enqueue(&tx, account, o))
        .collect::<Result<Vec<_>>>()?;
    tag_outbox(&tx, &ids, target, emoji)?;
    for id in &ids {
        tx.execute(
            "UPDATE outbox SET mark_message = ?2, mark_flag = ?3 WHERE id = ?1",
            params![id, original, crate::send::Mark::Answered.flag()],
        )?;
    }
    tx.commit()?;
    Ok(ids)
}
