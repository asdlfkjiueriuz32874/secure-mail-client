//! Nachgestellter SMTP-Server (Submission).

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use rustls::ServerConfig;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsAcceptor;

pub use crate::imap::Mode;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Misbehavior {
    #[default]
    None,
    /// Bietet kein STARTTLS an, aber AUTH im Klartext.
    NoStartTls,
    /// Nimmt die Nachricht an, bricht aber vor der Bestätigung ab
    /// (Annahme unklar).
    DropAfterData,
    /// Lehnt die Nachricht nach DATA dauerhaft ab (554).
    RejectData,
}

#[derive(Clone)]
pub struct Config {
    pub mode: Mode,
    pub tls: Arc<ServerConfig>,
    pub user: String,
    pub password: String,
    pub misbehavior: Misbehavior,
}

#[derive(Clone, Debug)]
pub struct Received {
    pub from: String,
    pub rcpt: Vec<String>,
    pub data: Vec<u8>,
}

#[derive(Default, Debug)]
pub struct Log {
    pub auth_in_plaintext: bool,
    pub auths: usize,
    pub failed_auths: usize,
    pub tls_handshakes: usize,
    /// Argumente von EHLO/HELO (Name, den der Client von sich angibt).
    pub hello: Vec<String>,
    /// Vom Server bestätigte Nachrichten.
    pub accepted: Vec<Received>,
    /// Empfangen, aber nicht bestätigt (Abbruch oder Ablehnung).
    pub unconfirmed: Vec<Received>,
}

pub struct SmtpServer {
    pub addr: SocketAddr,
    pub log: Arc<Mutex<Log>>,
}

impl SmtpServer {
    pub async fn start(config: Config) -> SmtpServer {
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
        SmtpServer { addr, log }
    }

    pub fn port(&self) -> u16 {
        self.addr.port()
    }

    pub fn log(&self) -> std::sync::MutexGuard<'_, Log> {
        self.log.lock().unwrap()
    }
}

#[derive(Default)]
struct Tx {
    authed: bool,
    from: Option<String>,
    rcpt: Vec<String>,
}

enum Next {
    Continue,
    Close,
    StartTls,
}

async fn handle(mut tcp: TcpStream, cfg: Config, log: Arc<Mutex<Log>>) -> std::io::Result<()> {
    let acceptor = TlsAcceptor::from(Arc::clone(&cfg.tls));
    match cfg.mode {
        Mode::ImplicitTls => {
            let mut tls = acceptor.accept(tcp).await?;
            log.lock().unwrap().tls_handshakes += 1;
            tls.write_all(b"220 localhost ESMTP Testserver\r\n").await?;
            session(&mut tls, &cfg, &log, true).await
        }
        Mode::StartTls => {
            tcp.write_all(b"220 localhost ESMTP Testserver\r\n").await?;
            let mut tx = Tx::default();
            loop {
                let Some(line) = read_line(&mut tcp).await? else {
                    return Ok(());
                };
                match command(&mut tcp, &cfg, &log, false, &mut tx, &line).await? {
                    Next::Continue => {}
                    Next::Close => return Ok(()),
                    Next::StartTls => {
                        let mut tls = acceptor.accept(tcp).await?;
                        log.lock().unwrap().tls_handshakes += 1;
                        return session(&mut tls, &cfg, &log, true).await;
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
    let mut tx = Tx::default();
    loop {
        let Some(line) = read_line(s).await? else {
            return Ok(());
        };
        match command(s, cfg, log, encrypted, &mut tx, &line).await? {
            Next::Continue => {}
            Next::Close | Next::StartTls => return Ok(()),
        }
    }
}

async fn command<S: AsyncRead + AsyncWrite + Unpin>(
    s: &mut S,
    cfg: &Config,
    log: &Arc<Mutex<Log>>,
    encrypted: bool,
    tx: &mut Tx,
    line: &str,
) -> std::io::Result<Next> {
    let upper = line.to_ascii_uppercase();
    let verb = upper.split(' ').next().unwrap_or("");
    match verb {
        "EHLO" | "HELO" => {
            log.lock()
                .unwrap()
                .hello
                .push(line.split(' ').nth(1).unwrap_or("").to_owned());
            let mut r = String::from("250-localhost\r\n");
            if !encrypted && cfg.misbehavior != Misbehavior::NoStartTls {
                r.push_str("250-STARTTLS\r\n");
            }
            r.push_str("250-8BITMIME\r\n250 AUTH PLAIN\r\n");
            s.write_all(r.as_bytes()).await?;
        }
        "STARTTLS" if !encrypted && cfg.misbehavior != Misbehavior::NoStartTls => {
            s.write_all(b"220 Bereit fuer TLS\r\n").await?;
            return Ok(Next::StartTls);
        }
        "AUTH" => {
            if !encrypted {
                log.lock().unwrap().auth_in_plaintext = true;
            }
            let arg = line.splitn(3, ' ').nth(2).unwrap_or("");
            let ok = decode_plain(arg)
                .map(|(u, p)| u == cfg.user && p == cfg.password)
                .unwrap_or(false);
            if ok && encrypted {
                tx.authed = true;
                log.lock().unwrap().auths += 1;
                s.write_all(b"235 2.7.0 Anmeldung erfolgreich\r\n").await?;
            } else {
                log.lock().unwrap().failed_auths += 1;
                s.write_all(b"535 5.7.8 Anmeldung fehlgeschlagen\r\n")
                    .await?;
            }
        }
        "MAIL" if tx.authed => {
            tx.from = Some(angle(line));
            tx.rcpt.clear();
            s.write_all(b"250 OK\r\n").await?;
        }
        "RCPT" if tx.authed && tx.from.is_some() => {
            tx.rcpt.push(angle(line));
            s.write_all(b"250 OK\r\n").await?;
        }
        "DATA" if tx.authed && !tx.rcpt.is_empty() => {
            s.write_all(b"354 Daten senden, Ende mit <CRLF>.<CRLF>\r\n")
                .await?;
            let data = read_data(s).await?;
            let rec = Received {
                from: tx.from.take().unwrap_or_default(),
                rcpt: std::mem::take(&mut tx.rcpt),
                data,
            };
            match cfg.misbehavior {
                Misbehavior::DropAfterData => {
                    log.lock().unwrap().unconfirmed.push(rec);
                    return Ok(Next::Close);
                }
                Misbehavior::RejectData => {
                    log.lock().unwrap().unconfirmed.push(rec);
                    s.write_all(b"554 5.7.1 Nachricht abgelehnt\r\n").await?;
                }
                _ => {
                    log.lock().unwrap().accepted.push(rec);
                    s.write_all(b"250 2.0.0 OK angenommen\r\n").await?;
                }
            }
        }
        "RSET" => {
            tx.from = None;
            tx.rcpt.clear();
            s.write_all(b"250 OK\r\n").await?;
        }
        "NOOP" => s.write_all(b"250 OK\r\n").await?,
        "QUIT" => {
            s.write_all(b"221 Auf Wiedersehen\r\n").await?;
            return Ok(Next::Close);
        }
        _ => {
            s.write_all(b"503 Falsche Reihenfolge oder unbekannt\r\n")
                .await?
        }
    }
    Ok(Next::Continue)
}

fn angle(line: &str) -> String {
    match (line.find('<'), line.find('>')) {
        (Some(a), Some(b)) if b > a => line[a + 1..b].to_owned(),
        _ => String::new(),
    }
}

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

async fn read_data<S: AsyncRead + Unpin>(s: &mut S) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let Some(line) = read_line(s).await? else {
            return Ok(out);
        };
        if line == "." {
            return Ok(out);
        }
        let line = line.strip_prefix('.').unwrap_or(&line);
        out.extend_from_slice(line.as_bytes());
        out.extend_from_slice(b"\r\n");
        if out.len() > 50 * 1024 * 1024 {
            return Ok(out);
        }
    }
}

/// AUTH PLAIN: base64("\0user\0pass").
fn decode_plain(b64: &str) -> Option<(String, String)> {
    let raw = base64_decode(b64.trim())?;
    let mut parts = raw.split(|b| *b == 0);
    let _authzid = parts.next()?;
    let user = String::from_utf8(parts.next()?.to_vec()).ok()?;
    let pass = String::from_utf8(parts.next()?.to_vec()).ok()?;
    Some((user, pass))
}

fn base64_decode(s: &str) -> Option<Vec<u8>> {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::new();
    let mut acc = 0u32;
    let mut bits = 0;
    for c in s.bytes() {
        if c == b'=' {
            break;
        }
        let v = T.iter().position(|&t| t == c)? as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}
