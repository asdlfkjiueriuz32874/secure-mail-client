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
}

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
    loop {
        let Some(line) = read_line(s).await? else {
            return Ok(());
        };
        let (tag, cmd, _) = split(&line);
        if !respond(s, cfg, log, encrypted, &tag, &cmd, &line).await? {
            return Ok(());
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
                "IMAP4rev1 LOGINDISABLED"
            } else {
                "IMAP4rev1 AUTH=PLAIN"
            };
            s.write_all(
                format!("* CAPABILITY {caps}\r\n{tag} OK CAPABILITY erledigt\r\n").as_bytes(),
            )
            .await?;
        }
        "NOOP" => s.write_all(format!("{tag} OK NOOP\r\n").as_bytes()).await?,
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
