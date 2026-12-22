//! Nachgestellter IMAP-Server.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use rustls::ServerConfig;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsAcceptor;

/// Verbindungsart des Servers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// TLS ab dem ersten Byte (IMAPS, Port 993).
    ImplicitTls,
    /// Klartext-Begrüßung, danach STARTTLS (Port 143).
    StartTls,
}

/// Gezieltes Fehlverhalten.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Misbehavior {
    #[default]
    None,
    /// Bietet kein STARTTLS an und lehnt es ab.
    NoStartTls,
    /// Hängt an die STARTTLS-Bestätigung eine eingeschleuste Klartextzeile.
    InjectAfterStartTls,
    /// Begrüßt mit PREAUTH statt OK: Sitzung ohne TLS und ohne Anmeldung.
    PreauthGreeting,
    /// Meldet LOGINDISABLED auch nach TLS (z. B. Anbieter mit OAuth-Pflicht).
    LoginDisabled,
}

#[derive(Clone)]
pub struct Config {
    pub mode: Mode,
    pub tls: Arc<ServerConfig>,
    pub user: String,
    pub password: String,
    pub misbehavior: Misbehavior,
    /// Postfachinhalt; Tests können ihn während des Laufs ändern.
    pub store: Shared,
}

/// Eine Nachricht im nachgestellten Postfach.
#[derive(Clone, Debug)]
pub struct Msg {
    pub uid: u32,
    pub flags: Vec<String>,
    pub raw: Vec<u8>,
    /// Änderungszähler (CONDSTORE, RFC 7162).
    pub modseq: u64,
}

#[derive(Clone, Debug)]
pub struct Mailbox {
    pub name: String,
    pub attrs: Vec<String>,
    pub uidvalidity: u32,
    pub uidnext: u32,
    pub messages: Vec<Msg>,
    /// Höchster Änderungszähler (CONDSTORE).
    pub highest_modseq: u64,
}

#[derive(Debug)]
pub struct Mailstore {
    pub mailboxes: Vec<Mailbox>,
    /// Verzögerung je FETCH-Antwort (für Tests mit Sperre während des Abgleichs).
    pub fetch_delay: std::time::Duration,
    /// Anzahl der FETCH-Befehle, die Nachrichteninhalte geladen haben.
    pub body_fetches: usize,
    /// Befehle, die den Server verändern würden (STORE, EXPUNGE, …).
    pub write_commands: usize,
    /// APPEND schlägt fehl (z. B. Ordner voll).
    pub append_fails: bool,
    /// Server ohne MOVE (RFC 6851) bzw. ohne UIDPLUS (RFC 4315).
    pub no_move: bool,
    pub no_uidplus: bool,
    /// Empfangene EXPUNGE ohne UID (entfernen alle `\Deleted`).
    pub plain_expunges: usize,
    /// Server ohne IDLE (RFC 2177).
    pub no_idle: bool,
    /// Begonnene IDLE-Befehle.
    pub idles: usize,
    /// Server mit CONDSTORE (RFC 7162) und ENABLE (RFC 5161).
    pub condstore: bool,
    /// FETCH-Befehle mit `CHANGEDSINCE`.
    pub changedsince_fetches: usize,
    /// FETCH-Befehle, die alle Markierungen geholt haben (ohne CHANGEDSINCE).
    pub full_flag_fetches: usize,
    /// Nachrichten, die beim nächsten DONE eintreffen: Der Server legt sie
    /// ab und meldet `* n EXISTS` vor dem `OK` auf DONE (wie echte Server
    /// mit ausstehenden Änderungen am Ende eines Befehls).
    pub arrive_on_done: Vec<Vec<u8>>,
    /// Empfangene Suchkriterien (`UID SEARCH …`, ohne „ALL“).
    pub searches: Vec<String>,
    /// Abonnierte Postfächer (SUBSCRIBE).
    pub subscribed: Vec<String>,
    /// `RENAME` und `DELETE` (Postfach) scheitern mit NO.
    pub folder_ops_fail: bool,
    /// Server ohne eigene Schlüsselwörter (PERMANENTFLAGS ohne `\*`):
    /// STORE mit Schlüsselwort scheitert mit NO.
    pub no_keywords: bool,
    /// Jedes STORE scheitert mit NO.
    pub store_fails: bool,
    /// STORE ohne `.SILENT` meldet keine Markierungen (wie Dovecot, wenn
    /// sich nichts ändert, oder Server, die nur über NOOP melden).
    pub quiet_store: bool,
    /// `SEARCH SINCE` nach der `Date:`-Kopfzeile auswerten (sonst wie
    /// bisher überlesen). Für Tests des Abgleich-Umfangs (Feature 35).
    pub honor_since: bool,
}

impl Default for Mailstore {
    fn default() -> Self {
        let mut s = Mailstore {
            mailboxes: Vec::new(),
            fetch_delay: std::time::Duration::ZERO,
            body_fetches: 0,
            write_commands: 0,
            append_fails: false,
            no_move: false,
            no_uidplus: false,
            plain_expunges: 0,
            no_idle: false,
            idles: 0,
            condstore: false,
            changedsince_fetches: 0,
            full_flag_fetches: 0,
            arrive_on_done: Vec::new(),
            searches: Vec::new(),
            subscribed: Vec::new(),
            folder_ops_fail: false,
            no_keywords: false,
            store_fails: false,
            quiet_store: false,
            honor_since: false,
        };
        s.create("INBOX", &[]);
        s
    }
}

impl Mailstore {
    pub fn create(&mut self, name: &str, attrs: &[&str]) {
        self.mailboxes.push(Mailbox {
            name: name.into(),
            attrs: attrs.iter().map(|a| a.to_string()).collect(),
            uidvalidity: 1000 + self.mailboxes.len() as u32,
            uidnext: 1,
            messages: Vec::new(),
            highest_modseq: 1,
        });
    }

    pub fn mailbox(&mut self, name: &str) -> &mut Mailbox {
        self.mailboxes
            .iter_mut()
            .find(|m| m.name == name)
            .expect("Postfach fehlt")
    }

    /// Legt eine Nachricht ab und gibt ihre UID zurück.
    pub fn add(&mut self, mailbox: &str, raw: &[u8], flags: &[&str]) -> u32 {
        let m = self.mailbox(mailbox);
        let uid = m.uidnext;
        m.uidnext += 1;
        m.highest_modseq += 1;
        let modseq = m.highest_modseq;
        m.messages.push(Msg {
            uid,
            flags: flags.iter().map(|f| f.to_string()).collect(),
            raw: raw.to_vec(),
            modseq,
        });
        uid
    }

    /// Setzt die Markierungen einer Nachricht (wie ein anderes Programm) und
    /// erhöht den Änderungszähler.
    pub fn set_flags(&mut self, mailbox: &str, uid: u32, flags: &[&str]) {
        let m = self.mailbox(mailbox);
        m.highest_modseq += 1;
        let modseq = m.highest_modseq;
        if let Some(msg) = m.messages.iter_mut().find(|x| x.uid == uid) {
            msg.flags = flags.iter().map(|f| f.to_string()).collect();
            msg.modseq = modseq;
        }
    }

    /// Simuliert ein neu angelegtes Postfach: neue UIDVALIDITY, neue UIDs.
    pub fn renumber(&mut self, mailbox: &str) {
        let m = self.mailbox(mailbox);
        m.uidvalidity += 1;
        let mut next = 1;
        for msg in &mut m.messages {
            msg.uid = next;
            next += 1;
        }
        m.uidnext = next;
    }
}

pub type Shared = Arc<Mutex<Mailstore>>;

/// Beobachtungen des Servers für Testprüfungen.
#[derive(Default, Debug)]
pub struct Log {
    /// LOGIN wurde über eine unverschlüsselte Verbindung empfangen.
    pub login_in_plaintext: bool,
    /// Erfolgreiche Anmeldungen.
    pub logins: usize,
    /// Abgelehnte Anmeldungen.
    pub failed_logins: usize,
    /// Abgeschlossene TLS-Handshakes.
    pub tls_handshakes: usize,
}

pub struct ImapServer {
    pub addr: SocketAddr,
    pub log: Arc<Mutex<Log>>,
}

impl ImapServer {
    pub async fn start(config: Config) -> ImapServer {
        let listener = TcpListener::bind((super::HOST, 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let log = Arc::new(Mutex::new(Log::default()));
        let log2 = Arc::clone(&log);
        tokio::spawn(async move {
            loop {
                let Ok((tcp, _)) = listener.accept().await else {
                    return;
                };
                let cfg = config.clone();
                let log = Arc::clone(&log2);
                tokio::spawn(async move {
                    let _ = handle(tcp, cfg, log).await;
                });
            }
        });
        ImapServer { addr, log }
    }

    pub fn port(&self) -> u16 {
        self.addr.port()
    }

    pub fn log(&self) -> std::sync::MutexGuard<'_, Log> {
        self.log.lock().unwrap()
    }
}

async fn handle(mut tcp: TcpStream, cfg: Config, log: Arc<Mutex<Log>>) -> std::io::Result<()> {
    let acceptor = TlsAcceptor::from(Arc::clone(&cfg.tls));
    match cfg.mode {
        Mode::ImplicitTls => {
            let mut tls = acceptor.accept(tcp).await?;
            log.lock().unwrap().tls_handshakes += 1;
            tls.write_all(b"* OK [CAPABILITY IMAP4rev1 AUTH=PLAIN] Testserver bereit\r\n")
                .await?;
            session(&mut tls, &cfg, &log, true).await
        }
        Mode::StartTls => {
            if cfg.misbehavior == Misbehavior::PreauthGreeting {
                tcp.write_all(b"* PREAUTH Testserver: bereits angemeldet\r\n")
                    .await?;
                return session(&mut tcp, &cfg, &log, false).await;
            }
            let caps = if cfg.misbehavior == Misbehavior::NoStartTls {
                "IMAP4rev1"
            } else {
                "IMAP4rev1 STARTTLS LOGINDISABLED"
            };
            tcp.write_all(format!("* OK [CAPABILITY {caps}] Testserver bereit\r\n").as_bytes())
                .await?;
            // Klartextphase: nur CAPABILITY, NOOP, STARTTLS, LOGIN (Fehlerfall).
            loop {
                let Some(line) = read_line(&mut tcp).await? else {
                    return Ok(());
                };
                let (tag, cmd, _) = split(&line);
                match cmd.as_str() {
                    "STARTTLS" if cfg.misbehavior != Misbehavior::NoStartTls => {
                        let mut reply = format!("{tag} OK Begin TLS\r\n");
                        if cfg.misbehavior == Misbehavior::InjectAfterStartTls {
                            reply.push_str(
                                "* OK [CAPABILITY IMAP4rev1 AUTH=PLAIN] eingeschleust\r\n",
                            );
                        }
                        tcp.write_all(reply.as_bytes()).await?;
                        let mut tls = acceptor.accept(tcp).await?;
                        log.lock().unwrap().tls_handshakes += 1;
                        return session(&mut tls, &cfg, &log, true).await;
                    }
                    _ => {
                        if !respond(&mut tcp, &cfg, &log, false, &tag, &cmd, &line).await? {
                            return Ok(());
                        }
                    }
                }
            }
        }
    }
}

async fn session<S: AsyncRead + AsyncWrite + Unpin>(
    s: &mut S,
    cfg: &Config,
    log: &Arc<Mutex<Log>>,
    encrypted: bool,
) -> std::io::Result<()> {
    let mut authed = false;
    let mut selected: Option<String> = None;
    let mut read_write = false;
    // Zuletzt gemeldete Nachrichtenzahl des gewählten Postfachs (wie ein
    // echter Server: Änderungen werden bei der nächsten Gelegenheit
    // gemeldet, auch wenn sie zwischen zwei Befehlen eintrafen).
    let mut reported: usize = 0;
    loop {
        let Some(line) = read_line(s).await? else {
            return Ok(());
        };
        let (tag, cmd, rest) = split(&line);
        if authed && encrypted {
            match cmd.as_str() {
                "LIST" => {
                    let out = {
                        let st = cfg.store.lock().unwrap();
                        let mut out = String::new();
                        for m in &st.mailboxes {
                            out.push_str(&format!(
                                "* LIST ({}) \"/\" {}\r\n",
                                m.attrs.join(" "),
                                quote(&m.name)
                            ));
                        }
                        out
                    };
                    s.write_all(format!("{out}{tag} OK LIST erledigt\r\n").as_bytes())
                        .await?;
                    continue;
                }
                "EXAMINE" | "SELECT" => {
                    let name = parse_args(&line).into_iter().next().unwrap_or_default();
                    let out = {
                        let st = cfg.store.lock().unwrap();
                        let condstore = st.condstore;
                        st.mailboxes.iter().find(|m| m.name == name).map(|m| {
                            let mut o = format!(
                                "* {} EXISTS\r\n* 0 RECENT\r\n* FLAGS (\\Answered \\Flagged \\Deleted \\Seen \\Draft)\r\n* OK [UIDVALIDITY {}] UIDs\r\n* OK [UIDNEXT {}] naechste UID\r\n",
                                m.messages.len(),
                                m.uidvalidity,
                                m.uidnext
                            );
                            if condstore {
                                o.push_str(&format!(
                                    "* OK [HIGHESTMODSEQ {}] Stand\r\n",
                                    m.highest_modseq
                                ));
                            }
                            o
                        })
                    };
                    match out {
                        Some(o) => {
                            reported = cfg
                                .store
                                .lock()
                                .unwrap()
                                .mailboxes
                                .iter()
                                .find(|m| m.name == name)
                                .map(|m| m.messages.len())
                                .unwrap_or(0);
                            selected = Some(name);
                            read_write = cmd == "SELECT";
                            let mode = if cmd == "EXAMINE" {
                                "READ-ONLY"
                            } else {
                                "READ-WRITE"
                            };
                            s.write_all(format!("{o}{tag} OK [{mode}] erledigt\r\n").as_bytes())
                                .await?;
                        }
                        None => {
                            selected = None;
                            s.write_all(format!("{tag} NO Postfach unbekannt\r\n").as_bytes())
                                .await?;
                        }
                    }
                    continue;
                }
                "STATUS" => {
                    let name = parse_args(&line).into_iter().next().unwrap_or_default();
                    let out = {
                        let st = cfg.store.lock().unwrap();
                        st.mailboxes.iter().find(|m| m.name == name).map(|m| {
                            let unseen = m
                                .messages
                                .iter()
                                .filter(|x| !x.flags.iter().any(|f| f == "\\Seen"))
                                .count();
                            format!(
                                "* STATUS {} (MESSAGES {} UIDNEXT {} UNSEEN {})\r\n",
                                quote(&m.name),
                                m.messages.len(),
                                m.uidnext,
                                unseen
                            )
                        })
                    };
                    match out {
                        Some(o) => {
                            s.write_all(format!("{o}{tag} OK STATUS erledigt\r\n").as_bytes())
                                .await?
                        }
                        None => {
                            s.write_all(format!("{tag} NO Postfach unbekannt\r\n").as_bytes())
                                .await?
                        }
                    }
                    continue;
                }
                "IDLE" => {
                    let Some(sel) = selected.clone() else {
                        s.write_all(format!("{tag} BAD kein Postfach gewaehlt\r\n").as_bytes())
                            .await?;
                        continue;
                    };
                    if !idle(s, cfg, &tag, &sel, &mut reported).await? {
                        return Ok(());
                    }
                    continue;
                }
                "NOOP" if selected.is_some() => {
                    let n = mailbox_len(cfg, selected.as_deref().unwrap_or(""));
                    let mut o = String::new();
                    if n != reported {
                        reported = n;
                        o = format!("* {n} EXISTS\r\n");
                    }
                    s.write_all(format!("{o}{tag} OK NOOP\r\n").as_bytes())
                        .await?;
                    continue;
                }
                "UID" => {
                    let Some(sel) = selected.clone() else {
                        s.write_all(format!("{tag} BAD kein Postfach gewaehlt\r\n").as_bytes())
                            .await?;
                        continue;
                    };
                    uid_command(s, cfg, &tag, &rest, &line, &sel, read_write).await?;
                    continue;
                }
                "APPEND" => {
                    append(s, cfg, &tag, &line).await?;
                    continue;
                }
                "CREATE" => {
                    let name = parse_args(&line).into_iter().next().unwrap_or_default();
                    let ok = {
                        let mut st = cfg.store.lock().unwrap();
                        st.write_commands += 1;
                        let ok = !name.is_empty() && !st.mailboxes.iter().any(|m| m.name == name);
                        if ok {
                            st.create(&name, &[]);
                        }
                        ok
                    };
                    let reply = if ok {
                        "OK CREATE erledigt"
                    } else {
                        "NO [ALREADYEXISTS] gibt es schon"
                    };
                    s.write_all(format!("{tag} {reply}\r\n").as_bytes()).await?;
                    continue;
                }
                "SUBSCRIBE" => {
                    let name = parse_args(&line).into_iter().next().unwrap_or_default();
                    cfg.store.lock().unwrap().subscribed.push(name);
                    s.write_all(format!("{tag} OK SUBSCRIBE erledigt\r\n").as_bytes())
                        .await?;
                    continue;
                }
                "UNSUBSCRIBE" => {
                    let name = parse_args(&line).into_iter().next().unwrap_or_default();
                    cfg.store.lock().unwrap().subscribed.retain(|n| *n != name);
                    s.write_all(format!("{tag} OK UNSUBSCRIBE erledigt\r\n").as_bytes())
                        .await?;
                    continue;
                }
                "RENAME" | "DELETE" => {
                    let args = parse_args(&line);
                    let from = args.first().cloned().unwrap_or_default();
                    let ok = {
                        let mut st = cfg.store.lock().unwrap();
                        st.write_commands += 1;
                        let exists =
                            |st: &Mailstore, n: &str| st.mailboxes.iter().any(|m| m.name == n);
                        if st.folder_ops_fail
                            || !exists(&st, &from)
                            || from.eq_ignore_ascii_case("INBOX")
                        {
                            false
                        } else if cmd == "DELETE" {
                            st.mailboxes.retain(|m| m.name != from);
                            true
                        } else {
                            let to = args.get(1).cloned().unwrap_or_default();
                            if to.is_empty() || exists(&st, &to) {
                                false
                            } else {
                                // Unterordner wandern mit (RFC 3501 6.3.5).
                                let child = format!("{from}/");
                                for m in st.mailboxes.iter_mut() {
                                    if m.name == from {
                                        m.name = to.clone();
                                    } else if let Some(rest) = m.name.strip_prefix(&child) {
                                        m.name = format!("{to}/{rest}");
                                    }
                                }
                                true
                            }
                        }
                    };
                    let reply = if ok {
                        format!("OK {cmd} erledigt")
                    } else {
                        format!("NO {cmd} abgelehnt")
                    };
                    s.write_all(format!("{tag} {reply}\r\n").as_bytes()).await?;
                    continue;
                }
                "STORE" | "EXPUNGE" | "COPY" | "MOVE" => {
                    {
                        let mut st = cfg.store.lock().unwrap();
                        st.write_commands += 1;
                        if cmd == "EXPUNGE" {
                            st.plain_expunges += 1;
                        }
                    }
                    s.write_all(format!("{tag} OK\r\n").as_bytes()).await?;
                    continue;
                }
                _ => {}
            }
        }
        let logins_before = log.lock().unwrap().logins;
        if !respond(s, cfg, log, encrypted, &tag, &cmd, &line).await? {
            return Ok(());
        }
        if cmd == "LOGIN" {
            authed = log.lock().unwrap().logins > logins_before;
        }
    }
}

fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Prüft, ob `uid` in einer Menge wie `1,3:5,9:*` liegt.
fn in_set(set: &str, uid: u32, max: u32) -> bool {
    set.split(',').any(|part| {
        let num = |x: &str| {
            if x == "*" {
                Some(max)
            } else {
                x.parse::<u32>().ok()
            }
        };
        match part.split_once(':') {
            Some((a, b)) => match (num(a), num(b)) {
                (Some(a), Some(b)) => (a.min(b)..=a.max(b)).contains(&uid),
                _ => false,
            },
            None => num(part) == Some(uid),
        }
    })
}

/// APPEND name (flags) {n}: Literal folgt nach der Fortsetzungsanfrage.
async fn append<S: AsyncRead + AsyncWrite + Unpin>(
    s: &mut S,
    cfg: &Config,
    tag: &str,
    line: &str,
) -> std::io::Result<()> {
    let args = parse_args(line);
    let name = args.first().cloned().unwrap_or_default();
    let flags: Vec<String> = match (line.find('('), line.find(')')) {
        (Some(a), Some(b)) if b > a => line[a + 1..b]
            .split_whitespace()
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    };
    let len: usize = line
        .rsplit_once('{')
        .and_then(|(_, r)| r.trim_end_matches('}').trim_end_matches('+').parse().ok())
        .unwrap_or(0);
    s.write_all(b"+ bereit\r\n").await?;
    let mut buf = vec![0u8; len];
    tokio::io::AsyncReadExt::read_exact(s, &mut buf).await?;
    // Zeilenende nach dem Literal.
    let _ = read_line(s).await?;
    let ok = {
        let mut st = cfg.store.lock().unwrap();
        if st.append_fails {
            false
        } else if st.mailboxes.iter().any(|m| m.name == name) {
            let refs: Vec<&str> = flags.iter().map(String::as_str).collect();
            st.add(&name, &buf, &refs);
            true
        } else {
            false
        }
    };
    if ok {
        s.write_all(format!("{tag} OK APPEND erledigt\r\n").as_bytes())
            .await?;
    } else {
        s.write_all(format!("{tag} NO APPEND fehlgeschlagen\r\n").as_bytes())
            .await?;
    }
    Ok(())
}

/// Einfache Auswertung von SEARCH-Kriterien (nur für Tests): ALL, CHARSET,
/// TEXT/FROM/TO/SUBJECT mit Zeichenkette, UNSEEN, FLAGGED. SINCE/BEFORE
/// werden überlesen (Datumsfilter prüft der Kern lokal).
fn search_terms(criteria: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut chars = criteria.chars().peekable();
    let mut tokens = Vec::new();
    while let Some(&c) = chars.peek() {
        if c == ' ' {
            chars.next();
        } else if c == '"' {
            chars.next();
            let mut v = String::new();
            while let Some(c) = chars.next() {
                match c {
                    '\\' => {
                        if let Some(n) = chars.next() {
                            v.push(n);
                        }
                    }
                    '"' => break,
                    _ => v.push(c),
                }
            }
            tokens.push(v);
        } else {
            let mut v = String::new();
            while let Some(&c) = chars.peek() {
                if c == ' ' {
                    break;
                }
                v.push(c);
                chars.next();
            }
            tokens.push(v);
        }
    }
    let mut it = tokens.into_iter();
    while let Some(t) = it.next() {
        let key = t.to_ascii_uppercase();
        match key.as_str() {
            "TEXT" | "FROM" | "TO" | "SUBJECT" | "CHARSET" | "SINCE" | "BEFORE" => {
                let v = it.next().unwrap_or_default();
                out.push((key, v));
            }
            // HEADER Feld Wert (RFC 3501 6.4.4).
            "HEADER" => {
                let field = it.next().unwrap_or_default().to_lowercase();
                let v = it.next().unwrap_or_default();
                out.push((key, format!("{field}\n{v}")));
            }
            _ => out.push((key, String::new())),
        }
    }
    out
}

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];

/// (Jahr, Monat, Tag) aus `d-Mon-yyyy` bzw. aus einer `Date:`-Kopfzeile.
fn ymd(tokens: &[&str]) -> Option<(i32, usize, u32)> {
    let mi = tokens
        .iter()
        .position(|t| MONTHS.contains(&t.to_ascii_lowercase().as_str()))?;
    let month = MONTHS
        .iter()
        .position(|m| *m == tokens[mi].to_ascii_lowercase())?
        + 1;
    let day: u32 = tokens.get(mi.checked_sub(1)?)?.parse().ok()?;
    let year: i32 = tokens.get(mi + 1)?.parse().ok()?;
    Some((year, month, day))
}

/// `SINCE`: Datum der Nachricht (aus `Date:`) am oder nach dem Tag.
fn since_match(m: &Msg, value: &str) -> bool {
    let Some(since) = ymd(&value.split('-').collect::<Vec<_>>()) else {
        return true;
    };
    let raw = String::from_utf8_lossy(&m.raw).into_owned();
    let date = raw
        .lines()
        .take_while(|l| !l.trim().is_empty())
        .find_map(|l| l.strip_prefix("Date:"))
        .and_then(|d| {
            ymd(&d
                .split(|c: char| c.is_whitespace() || c == ',')
                .filter(|t| !t.is_empty())
                .collect::<Vec<_>>())
        });
    date.is_none_or(|d| d >= since)
}

fn search_match(m: &Msg, (key, value): &(String, String)) -> bool {
    let raw = String::from_utf8_lossy(&m.raw).to_lowercase();
    let v = value.to_lowercase();
    let header = |name: &str| {
        raw.lines()
            .take_while(|l| !l.trim().is_empty())
            .filter(|l| l.starts_with(&format!("{name}:")))
            .any(|l| l.contains(&v))
    };
    match key.as_str() {
        "TEXT" => raw.contains(&v),
        "FROM" => header("from"),
        "TO" => header("to"),
        "SUBJECT" => header("subject"),
        "HEADER" => value.split_once('\n').is_some_and(|(field, v)| {
            raw.lines()
                .take_while(|l| !l.trim().is_empty())
                .filter(|l| l.starts_with(&format!("{field}:")))
                .any(|l| l.contains(&v.to_lowercase()))
        }),
        "UNSEEN" => !m.flags.iter().any(|f| f == "\\Seen"),
        "FLAGGED" => m.flags.iter().any(|f| f == "\\Flagged"),
        _ => true,
    }
}

#[allow(clippy::too_many_arguments)]
async fn uid_command<S: AsyncWrite + Unpin>(
    s: &mut S,
    cfg: &Config,
    tag: &str,
    rest: &str,
    line: &str,
    selected: &str,
    read_write: bool,
) -> std::io::Result<()> {
    let mut it = rest.splitn(3, ' ');
    let sub = it.next().unwrap_or("").to_ascii_uppercase();
    match sub.as_str() {
        "SEARCH" => {
            let criteria = rest[sub.len()..].trim().to_owned();
            let uids: Vec<String> = {
                let mut st = cfg.store.lock().unwrap();
                if !criteria.eq_ignore_ascii_case("ALL") {
                    st.searches.push(criteria.clone());
                }
                let terms = search_terms(&criteria);
                let honor_since = st.honor_since;
                st.mailbox(selected)
                    .messages
                    .iter()
                    .filter(|m| {
                        terms.iter().all(|t| {
                            if honor_since && t.0 == "SINCE" {
                                since_match(m, &t.1)
                            } else {
                                search_match(m, t)
                            }
                        })
                    })
                    .map(|m| m.uid.to_string())
                    .collect()
            };
            s.write_all(format!("* SEARCH {}\r\n{tag} OK SEARCH\r\n", uids.join(" ")).as_bytes())
                .await?;
        }
        "FETCH" => {
            let set = it.next().unwrap_or("").to_owned();
            let items = it.next().unwrap_or("").to_ascii_uppercase();
            let (msgs, delay) = {
                let mut st = cfg.store.lock().unwrap();
                let delay = st.fetch_delay;
                if items.contains("BODY") {
                    st.body_fetches += 1;
                }
                // CHANGEDSINCE n: nur Nachrichten mit größerem Zähler.
                let since: Option<u64> = items
                    .split("CHANGEDSINCE ")
                    .nth(1)
                    .and_then(|r| r.trim_end_matches(')').trim().parse().ok());
                if items.contains("FLAGS") && !items.contains("BODY") {
                    if since.is_some() {
                        st.changedsince_fetches += 1;
                    } else {
                        st.full_flag_fetches += 1;
                    }
                }
                let mb = st.mailbox(selected);
                let max = mb.messages.iter().map(|m| m.uid).max().unwrap_or(0);
                let msgs: Vec<(usize, Msg)> = mb
                    .messages
                    .iter()
                    .enumerate()
                    .filter(|(_, m)| in_set(&set, m.uid, max))
                    .filter(|(_, m)| since.is_none_or(|n| m.modseq > n))
                    .map(|(i, m)| (i + 1, m.clone()))
                    .collect();
                (msgs, delay)
            };
            for (seq, m) in msgs {
                if !delay.is_zero() {
                    tokio::time::sleep(delay).await;
                }
                let mut parts = vec![format!("UID {}", m.uid)];
                if items.contains("FLAGS") {
                    parts.push(format!("FLAGS ({})", m.flags.join(" ")));
                }
                if items.contains("RFC822.SIZE") {
                    parts.push(format!("RFC822.SIZE {}", m.raw.len()));
                }
                if items.contains("INTERNALDATE") {
                    parts.push("INTERNALDATE \"02-Dec-2026 10:00:00 +0000\"".into());
                }
                let mut head = format!("* {seq} FETCH ({}", parts.join(" "));
                let body: Option<Vec<u8>> = if items.contains("BODY.PEEK[HEADER]") {
                    let end = m
                        .raw
                        .windows(4)
                        .position(|w| w == b"\r\n\r\n")
                        .map(|p| p + 4)
                        .unwrap_or(m.raw.len());
                    head.push_str(&format!(" BODY[HEADER] {{{end}}}\r\n"));
                    Some(m.raw[..end].to_vec())
                } else if items.contains("BODY.PEEK[]") {
                    head.push_str(&format!(" BODY[] {{{}}}\r\n", m.raw.len()));
                    Some(m.raw.clone())
                } else {
                    None
                };
                s.write_all(head.as_bytes()).await?;
                if let Some(b) = body {
                    s.write_all(&b).await?;
                }
                s.write_all(b")\r\n").await?;
            }
            s.write_all(format!("{tag} OK FETCH\r\n").as_bytes())
                .await?;
        }
        "MOVE" | "COPY" | "STORE" | "EXPUNGE" => {
            let args = parse_args(line);
            let set = args.get(1).cloned().unwrap_or_default();
            let reply = {
                let mut st = cfg.store.lock().unwrap();
                st.write_commands += 1;
                let allowed = match sub.as_str() {
                    "MOVE" => !st.no_move,
                    "EXPUNGE" => !st.no_uidplus,
                    _ => true,
                };
                if !read_write {
                    format!("{tag} NO nur lesend gewaehlt\r\n")
                } else if !allowed {
                    format!("{tag} BAD nicht unterstuetzt\r\n")
                } else {
                    uid_write(&mut st, &sub, &set, &args, selected)
                        .map(|untagged| format!("{untagged}{tag} OK {sub} erledigt\r\n"))
                        .unwrap_or_else(|| format!("{tag} NO {sub} fehlgeschlagen\r\n"))
                }
            };
            s.write_all(reply.as_bytes()).await?;
        }
        _ => {
            cfg.store.lock().unwrap().write_commands += 1;
            s.write_all(format!("{tag} OK\r\n").as_bytes()).await?;
        }
    }
    Ok(())
}

/// Führt UID MOVE/COPY/STORE/EXPUNGE aus. Gibt die ungetaggten Antworten
/// zurück (`* n EXPUNGE`), `None` bei unbekanntem Zielordner.
fn uid_write(
    st: &mut Mailstore,
    sub: &str,
    set: &str,
    args: &[String],
    selected: &str,
) -> Option<String> {
    let max = st
        .mailbox(selected)
        .messages
        .iter()
        .map(|m| m.uid)
        .max()
        .unwrap_or(0);
    let mut out = String::new();
    match sub {
        "COPY" | "MOVE" => {
            let dest = args.get(2)?.clone();
            if !st.mailboxes.iter().any(|m| m.name == dest) {
                return None;
            }
            let picked: Vec<Msg> = st
                .mailbox(selected)
                .messages
                .iter()
                .filter(|m| in_set(set, m.uid, max))
                .cloned()
                .collect();
            for m in &picked {
                let flags: Vec<&str> = m
                    .flags
                    .iter()
                    .map(String::as_str)
                    .filter(|f| *f != "\\Deleted")
                    .collect();
                st.add(&dest, &m.raw, &flags);
            }
            if sub == "MOVE" {
                out = remove(st.mailbox(selected), |m| in_set(set, m.uid, max));
            }
        }
        "STORE" => {
            let op = args
                .get(2)
                .map(|a| a.to_ascii_uppercase())
                .unwrap_or_default();
            let flags: Vec<String> = args[3..]
                .iter()
                .map(|f| f.trim_matches(|c| c == '(' || c == ')').to_owned())
                .filter(|f| !f.is_empty())
                .collect();
            if st.store_fails || (st.no_keywords && flags.iter().any(|f| !f.starts_with('\\'))) {
                return None;
            }
            let silent = op.contains(".SILENT") || st.quiet_store;
            let mb = st.mailbox(selected);
            mb.highest_modseq += 1;
            let modseq = mb.highest_modseq;
            for (i, m) in mb
                .messages
                .iter_mut()
                .enumerate()
                .filter(|(_, m)| in_set(set, m.uid, max))
            {
                m.modseq = modseq;
                for f in &flags {
                    if op.starts_with('+') && !m.flags.contains(f) {
                        m.flags.push(f.clone());
                    } else if op.starts_with('-') {
                        m.flags.retain(|x| x != f);
                    }
                }
                // Ohne .SILENT meldet der Server die neuen Markierungen.
                if !silent {
                    out.push_str(&format!(
                        "* {} FETCH (UID {} FLAGS ({}))\r\n",
                        i + 1,
                        m.uid,
                        m.flags.join(" ")
                    ));
                }
            }
        }
        "EXPUNGE" => {
            out = remove(st.mailbox(selected), |m| {
                in_set(set, m.uid, max) && m.flags.iter().any(|f| f == "\\Deleted")
            });
        }
        _ => {}
    }
    Some(out)
}

/// Entfernt Nachrichten und meldet sie als `* n EXPUNGE` (absteigend).
fn remove(mb: &mut Mailbox, pick: impl Fn(&Msg) -> bool) -> String {
    let mut out = String::new();
    for i in (0..mb.messages.len()).rev() {
        if pick(&mb.messages[i]) {
            mb.messages.remove(i);
            out.push_str(&format!("* {} EXPUNGE\r\n", i + 1));
        }
    }
    out
}

/// IDLE (RFC 2177): meldet neue Nachrichten im gewählten Postfach mit
/// `* n EXISTS`, bis der Client `DONE` sendet. `false` = Verbindung beendet.
fn mailbox_len(cfg: &Config, mailbox: &str) -> usize {
    let st = cfg.store.lock().unwrap();
    st.mailboxes
        .iter()
        .find(|m| m.name == mailbox)
        .map(|m| m.messages.len())
        .unwrap_or(0)
}

async fn idle<S: AsyncRead + AsyncWrite + Unpin>(
    s: &mut S,
    cfg: &Config,
    tag: &str,
    mailbox: &str,
    known: &mut usize,
) -> std::io::Result<bool> {
    let count = |cfg: &Config| mailbox_len(cfg, mailbox);
    cfg.store.lock().unwrap().idles += 1;
    s.write_all(b"+ idling\r\n").await?;
    // Seit der letzten Meldung eingetroffene Nachrichten sofort melden.
    let n = count(cfg);
    if n != *known {
        *known = n;
        s.write_all(format!("* {n} EXISTS\r\n").as_bytes()).await?;
    }
    let mut buf = Vec::new();
    loop {
        let mut b = [0u8; 1];
        tokio::select! {
            r = s.read(&mut b) => {
                if r? == 0 {
                    return Ok(false);
                }
                buf.push(b[0]);
                if buf.ends_with(b"\r\n") {
                    let line = String::from_utf8_lossy(&buf).trim().to_ascii_uppercase();
                    buf.clear();
                    if line == "DONE" {
                        let arrived = {
                            let mut st = cfg.store.lock().unwrap();
                            match st.arrive_on_done.pop() {
                                Some(raw) => {
                                    st.add(mailbox, &raw, &[]);
                                    true
                                }
                                None => false,
                            }
                        };
                        if arrived {
                            let n = count(cfg);
                            *known = n;
                            s.write_all(format!("* {n} EXISTS\r\n").as_bytes()).await?;
                        }
                        s.write_all(format!("{tag} OK IDLE beendet\r\n").as_bytes()).await?;
                        return Ok(true);
                    }
                }
            }
            _ = tokio::time::sleep(std::time::Duration::from_millis(30)) => {
                let n = count(cfg);
                if n != *known {
                    *known = n;
                    s.write_all(format!("* {n} EXISTS\r\n").as_bytes()).await?;
                }
            }
        }
    }
}

/// Beantwortet einen Befehl. `false` = Verbindung beenden.
async fn respond<S: AsyncWrite + Unpin>(
    s: &mut S,
    cfg: &Config,
    log: &Arc<Mutex<Log>>,
    encrypted: bool,
    tag: &str,
    cmd: &str,
    line: &str,
) -> std::io::Result<bool> {
    let login_disabled = !encrypted || cfg.misbehavior == Misbehavior::LoginDisabled;
    match cmd {
        "CAPABILITY" => {
            let caps = if login_disabled {
                "IMAP4rev1 LOGINDISABLED".to_owned()
            } else {
                let st = cfg.store.lock().unwrap();
                let mut c = String::from("IMAP4rev1 AUTH=PLAIN");
                if !st.no_move {
                    c.push_str(" MOVE");
                }
                if !st.no_uidplus {
                    c.push_str(" UIDPLUS");
                }
                if !st.no_idle {
                    c.push_str(" IDLE");
                }
                if st.condstore {
                    c.push_str(" CONDSTORE ENABLE");
                }
                c
            };
            s.write_all(
                format!("* CAPABILITY {caps}\r\n{tag} OK CAPABILITY erledigt\r\n").as_bytes(),
            )
            .await?;
        }
        "NOOP" => s.write_all(format!("{tag} OK NOOP\r\n").as_bytes()).await?,
        "ENABLE"
            if cfg.store.lock().unwrap().condstore
                && line.to_ascii_uppercase().contains("CONDSTORE") =>
        {
            s.write_all(format!("* ENABLED CONDSTORE\r\n{tag} OK ENABLE\r\n").as_bytes())
                .await?;
        }
        "LOGOUT" => {
            s.write_all(format!("* BYE Auf Wiedersehen\r\n{tag} OK LOGOUT\r\n").as_bytes())
                .await?;
            return Ok(false);
        }
        "LOGIN" => {
            if !encrypted {
                log.lock().unwrap().login_in_plaintext = true;
            }
            let args = parse_args(line);
            let ok = !login_disabled
                && args.len() == 2
                && args[0] == cfg.user
                && args[1] == cfg.password;
            if ok {
                log.lock().unwrap().logins += 1;
                s.write_all(format!("{tag} OK [CAPABILITY IMAP4rev1] angemeldet\r\n").as_bytes())
                    .await?;
            } else {
                log.lock().unwrap().failed_logins += 1;
                s.write_all(
                    format!("{tag} NO [AUTHENTICATIONFAILED] Anmeldung fehlgeschlagen\r\n")
                        .as_bytes(),
                )
                .await?;
            }
        }
        _ => {
            s.write_all(format!("{tag} BAD unbekannter Befehl\r\n").as_bytes())
                .await?;
        }
    }
    Ok(true)
}

/// Liest eine Zeile byteweise (ohne Puffer, damit nach STARTTLS nichts
/// Unverschlüsseltes hängen bleibt). `None` bei Verbindungsende.
async fn read_line<S: AsyncRead + Unpin>(s: &mut S) -> std::io::Result<Option<String>> {
    let mut buf = Vec::new();
    loop {
        let mut b = [0u8; 1];
        if s.read(&mut b).await? == 0 {
            return Ok(None);
        }
        buf.push(b[0]);
        if buf.ends_with(b"\r\n") {
            buf.truncate(buf.len() - 2);
            return Ok(Some(String::from_utf8_lossy(&buf).into_owned()));
        }
        if buf.len() > 64 * 1024 {
            return Ok(None);
        }
    }
}

fn split(line: &str) -> (String, String, String) {
    let mut it = line.splitn(3, ' ');
    let tag = it.next().unwrap_or("").to_owned();
    let cmd = it.next().unwrap_or("").to_ascii_uppercase();
    let rest = it.next().unwrap_or("").to_owned();
    (tag, cmd, rest)
}

/// Argumente nach dem Befehl: Atome oder "quoted strings".
fn parse_args(line: &str) -> Vec<String> {
    let (_, _, rest) = split(line);
    let mut out = Vec::new();
    let mut chars = rest.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c == ' ' {
            chars.next();
        } else if c == '"' {
            chars.next();
            let mut s = String::new();
            while let Some(c) = chars.next() {
                match c {
                    '\\' => {
                        if let Some(n) = chars.next() {
                            s.push(n)
                        }
                    }
                    '"' => break,
                    _ => s.push(c),
                }
            }
            out.push(s);
        } else {
            let mut s = String::new();
            while let Some(&c) = chars.peek() {
                if c == ' ' {
                    break;
                }
                s.push(c);
                chars.next();
            }
            out.push(s);
        }
    }
    out
}
