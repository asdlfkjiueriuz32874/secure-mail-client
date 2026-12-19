//! WebSocket-Tunnel über einen Relay (Protokoll `smc-relay.v1`, siehe
//! `asdlfkjiueriuz32874/secure-mail-relay`, `PROTOCOL.md`).
//!
//! - Ist ein Relay eingestellt, gehen **alle** Verbindungen des Kerns über
//!   ihn: IMAP direkt über [`connect_tcp`], SMTP über eine lokale
//!   Weiterleitung ([`Forwarder`]), HTTPS (DAV, Schlüsselsuche, Bilder)
//!   über einen lokalen CONNECT-Proxy ([`http_builder`]).
//! - Ausfall: Es gibt nie eine Direktverbindung, solange der Relay
//!   eingeschaltet ist (auch wenn er gesperrt oder nicht erreichbar ist).
//! - Die TLS-Sitzung zum Mail- bzw. DAV-Server beginnt hier im Kern und
//!   endet am Zielserver; der Relay sieht nur Ziel, Zeit und Datenmenge.
//! - Verbindung zum Relay: TLS mit normaler Zertifikatsprüfung, optional
//!   zusätzlich Schlüssel-Pin; Bearer-Token aus dem Schlüsselbund.
//! - Lokale Weiterleitung und Proxy lauschen nur auf 127.0.0.1. Der Proxy
//!   verlangt ein Zufallspasswort je Programmstart; die Weiterleitung lebt
//!   nur so lange wie die SMTP-Verbindung.

use std::fmt;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use base64::Engine as _;
use futures::{SinkExt, StreamExt};
use serde::Serialize;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;
use tokio_rustls::TlsConnector;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use zeroize::Zeroizing;

use crate::error::{Error, Result};
use crate::tls::{self, Trust};

pub use url::Url;

/// Protokollkennung.
pub const SUBPROTOCOL: &str = "smc-relay.v1";
/// Abstand der Keepalive-Pings (der Relay beendet nach 120 s ohne Frame).
pub const PING_EVERY: Duration = Duration::from_secs(30);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_FRAME: usize = 64 * 1024;
const MAX_CONTROL: usize = 1024;

/// Verbindung zu einem Ziel: direkt oder durch den Relay.
pub trait Io: AsyncRead + AsyncWrite + Unpin + Send + fmt::Debug {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send + fmt::Debug> Io for T {}
pub type Conn = Box<dyn Io>;

/// Geprüfte Relay-Einstellung.
#[derive(Clone)]
pub struct RelayConfig {
    url: url::Url,
    token: Zeroizing<String>,
    pin: Option<[u8; 32]>,
    trust: Trust,
}

impl fmt::Debug for RelayConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RelayConfig")
            .field("url", &self.url.as_str())
            .field("token", &"…")
            .field("pin", &self.pin.is_some())
            .finish()
    }
}

/// Prüft eine Relay-Adresse: `wss://`, ohne Benutzerdaten, Abfrage oder
/// Fragment; ohne Pfad gilt `/v1/tunnel`. Ohne Schema wird `wss://`
/// ergänzt. `ws://` (ohne TLS) nur für Loopback (`127.0.0.0/8`, `::1`,
/// `localhost`), z. B. für einen lokalen Relay zum Testen: Token und
/// Tunnel verlassen dann den Rechner nicht.
pub fn parse_url(s: &str) -> Result<url::Url> {
    let s = s.trim();
    let with_scheme = if s.contains("://") {
        s.to_owned()
    } else {
        format!("wss://{s}")
    };
    let mut u = url::Url::parse(&with_scheme)
        .map_err(|_| Error::InvalidInput("Relay-Adresse ist ungültig"))?;
    match u.scheme() {
        "wss" => {}
        "ws" if is_loopback(&u) => {}
        "ws" => {
            return Err(Error::InvalidInput(
                "ws:// ohne TLS nur für 127.0.0.1, ::1 oder localhost; sonst wss://",
            ));
        }
        _ => {
            return Err(Error::InvalidInput(
                "Relay-Adresse muss mit wss:// beginnen",
            ));
        }
    }
    if u.host_str().is_none_or(str::is_empty)
        || !u.username().is_empty()
        || u.password().is_some()
        || u.query().is_some()
        || u.fragment().is_some()
    {
        return Err(Error::InvalidInput("Relay-Adresse ist ungültig"));
    }
    if u.path().is_empty() || u.path() == "/" {
        u.set_path("/v1/tunnel");
    }
    Ok(u)
}

fn is_loopback(u: &url::Url) -> bool {
    match u.host() {
        Some(url::Host::Ipv4(a)) => a.is_loopback(),
        Some(url::Host::Ipv6(a)) => a.is_loopback(),
        Some(url::Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        None => false,
    }
}

/// Pin als 64 Hex-Zeichen oder Base64 (optional mit Präfix `sha256/`).
pub fn parse_pin(s: &str) -> Result<[u8; 32]> {
    let t = s.trim().trim_start_matches("sha256/");
    let bytes = if t.len() == 64 && t.bytes().all(|b| b.is_ascii_hexdigit()) {
        (0..32)
            .map(|i| u8::from_str_radix(&t[2 * i..2 * i + 2], 16).unwrap_or(0))
            .collect::<Vec<_>>()
    } else {
        base64::engine::general_purpose::STANDARD
            .decode(t)
            .map_err(|_| Error::InvalidInput("Pin: SHA-256 als Hex oder Base64"))?
    };
    bytes
        .try_into()
        .map_err(|_| Error::InvalidInput("Pin: SHA-256 als Hex oder Base64"))
}

/// Prüft ein Token: 20 bis 512 sichtbare ASCII-Zeichen.
pub fn check_token(t: &str) -> Result<()> {
    if (20..=512).contains(&t.len()) && t.bytes().all(|b| b.is_ascii_graphic()) {
        Ok(())
    } else {
        Err(Error::InvalidInput(
            "Relay-Token ist ungültig (20 bis 512 Zeichen, ohne Leerzeichen)",
        ))
    }
}

impl RelayConfig {
    pub fn new(url: &str, token: &str, pin: Option<&str>, trust: Trust) -> Result<RelayConfig> {
        check_token(token)?;
        Ok(RelayConfig {
            url: parse_url(url)?,
            token: Zeroizing::new(token.to_owned()),
            pin: pin
                .filter(|p| !p.trim().is_empty())
                .map(parse_pin)
                .transpose()?,
            trust,
        })
    }

    pub fn url(&self) -> &url::Url {
        &self.url
    }

    /// Token (nur für den Kern, z. B. beim Ändern der Einstellung).
    pub fn token(&self) -> &str {
        &self.token
    }
}

// ------------------------------------------------------------ Einstellung

/// Prozessweite Einstellung für alle Verbindungen des Kerns.
#[derive(Clone, Debug, Default)]
pub enum Mode {
    /// Direktverbindungen (Standard).
    #[default]
    Direct,
    /// Alles über den Relay.
    Relay(Arc<RelayConfig>),
    /// Relay eingeschaltet, aber nicht nutzbar (z. B. Token fehlt): keine
    /// Verbindungen, auch keine direkten.
    Blocked(&'static str),
}

static MODE: RwLock<Mode> = RwLock::new(Mode::Direct);

/// Setzt die Einstellung. Ein laufender Proxy wird beendet; der nächste
/// Aufruf startet ihn mit der neuen Einstellung.
pub fn set_mode(m: Mode) {
    *MODE.write().unwrap_or_else(|e| e.into_inner()) = m;
    stop_proxy();
    let mut st = STATUS.lock().unwrap_or_else(|e| e.into_inner());
    *st = match &*MODE.read().unwrap_or_else(|e| e.into_inner()) {
        Mode::Direct => RelayStatus::off(),
        Mode::Relay(_) => RelayStatus::unknown(),
        Mode::Blocked(why) => RelayStatus::down((*why).to_owned()),
    };
}

pub fn mode() -> Mode {
    MODE.read().unwrap_or_else(|e| e.into_inner()).clone()
}

fn active() -> Result<Option<Arc<RelayConfig>>> {
    match mode() {
        Mode::Direct => Ok(None),
        Mode::Relay(c) => Ok(Some(c)),
        Mode::Blocked(why) => Err(Error::RelayUnavailable(why.to_owned())),
    }
}

// ----------------------------------------------------------------- Status

/// Zustand für die Anzeige (grün verbunden, rot getrennt).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayStatus {
    /// `off`, `unknown`, `connected`, `disconnected`.
    pub state: &'static str,
    /// Grund der Trennung (ohne Token oder Inhalte).
    pub error: Option<String>,
    /// Zeitpunkt der letzten Änderung (Unix-Sekunden).
    pub since: i64,
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

impl RelayStatus {
    fn off() -> RelayStatus {
        RelayStatus {
            state: "off",
            error: None,
            since: now(),
        }
    }
    fn unknown() -> RelayStatus {
        RelayStatus {
            state: "unknown",
            error: None,
            since: now(),
        }
    }
    fn up() -> RelayStatus {
        RelayStatus {
            state: "connected",
            error: None,
            since: now(),
        }
    }
    fn down(e: String) -> RelayStatus {
        RelayStatus {
            state: "disconnected",
            error: Some(e),
            since: now(),
        }
    }
}

static STATUS: Mutex<RelayStatus> = Mutex::new(RelayStatus {
    state: "off",
    error: None,
    since: 0,
});

pub fn status() -> RelayStatus {
    STATUS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn record(r: &Result<()>) {
    let mut st = STATUS.lock().unwrap_or_else(|e| e.into_inner());
    let next = match r {
        Ok(()) => RelayStatus::up(),
        // Abgelehntes Ziel heißt: Relay erreichbar.
        Err(Error::RelayRejected(_)) => RelayStatus::up(),
        Err(e) => RelayStatus::down(e.to_string()),
    };
    if st.state != next.state || st.error != next.error {
        *st = next;
    }
}

// ----------------------------------------------------------------- Tunnel

type Ws = tokio_tungstenite::WebSocketStream<Conn>;

/// TCP (und TLS) zum Relay; `ws://` nur mit Gegenstelle auf Loopback.
async fn connect_relay(cfg: &RelayConfig) -> Result<Conn> {
    let host = cfg.url.host_str().ok_or(Error::Protocol)?.to_owned();
    let port = cfg
        .url
        .port_or_known_default()
        .ok_or(Error::InvalidInput("Relay-Adresse ist ungültig"))?;
    // IPv6-Literale stehen in der URL in Klammern.
    let dial_host = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_owned();
    let tcp = timeout(
        CONNECT_TIMEOUT,
        TcpStream::connect((dial_host.as_str(), port)),
    )
    .await
    .map_err(|_| Error::RelayUnavailable("Zeitüberschreitung".into()))?
    .map_err(|_| Error::RelayUnavailable("nicht erreichbar".into()))?;
    let _ = tcp.set_nodelay(true);
    Ok(if cfg.url.scheme() == "ws" {
        // Nur Loopback (parse_url); zusätzlich die tatsächliche Gegenstelle prüfen.
        let peer = tcp.peer_addr().map_err(|_| Error::Connect)?;
        if !peer.ip().is_loopback() {
            return Err(Error::RelayUnavailable("ws:// nur auf Loopback".into()));
        }
        Box::new(tcp)
    } else {
        Box::new(tls_to_relay(cfg, &dial_host, tcp).await?)
    })
}

async fn handshake(cfg: &RelayConfig) -> Result<Ws> {
    let stream = connect_relay(cfg).await?;
    let mut req = cfg
        .url
        .as_str()
        .into_client_request()
        .map_err(|_| Error::InvalidInput("Relay-Adresse ist ungültig"))?;
    let h = req.headers_mut();
    h.insert(
        "Authorization",
        HeaderValue::from_str(&format!("Bearer {}", cfg.token.as_str()))
            .map_err(|_| Error::Protocol)?,
    );
    h.insert(
        "Sec-WebSocket-Protocol",
        HeaderValue::from_static(SUBPROTOCOL),
    );
    handshake_ws(req, stream).await
}

async fn tls_to_relay(
    cfg: &RelayConfig,
    host: &str,
    tcp: TcpStream,
) -> Result<tokio_rustls::client::TlsStream<TcpStream>> {
    let connector = TlsConnector::from(tls::relay_client_config(&cfg.trust, cfg.pin)?);
    let tls_stream = timeout(
        CONNECT_TIMEOUT,
        connector.connect(tls::server_name(host)?, tcp),
    )
    .await
    .map_err(|_| Error::RelayUnavailable("Zeitüberschreitung".into()))?
    .map_err(|e| match tls::classify(&e) {
        Error::Certificate => Error::RelayUnavailable("Zertifikat oder Pin passt nicht".into()),
        _ => Error::RelayUnavailable("TLS fehlgeschlagen".into()),
    })?;
    Ok(tls_stream)
}

async fn handshake_ws(
    req: tokio_tungstenite::tungstenite::handshake::client::Request,
    stream: Conn,
) -> Result<Ws> {
    let ws_cfg = tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default()
        .max_message_size(Some(MAX_FRAME * 4))
        .max_frame_size(Some(MAX_FRAME * 4));
    let (ws, resp) = timeout(
        CONNECT_TIMEOUT,
        tokio_tungstenite::client_async_with_config(req, stream, Some(ws_cfg)),
    )
    .await
    .map_err(|_| Error::RelayUnavailable("Zeitüberschreitung".into()))?
    .map_err(|e| {
        use tokio_tungstenite::tungstenite::Error as W;
        match e {
            W::Http(r) if r.status() == 401 => Error::RelayAuth,
            W::Http(r) if r.status() == 429 => {
                Error::RelayUnavailable("zu viele Verbindungen".into())
            }
            _ => Error::RelayUnavailable("Anmeldung am Relay fehlgeschlagen".into()),
        }
    })?;
    if resp
        .headers()
        .get("Sec-WebSocket-Protocol")
        .and_then(|v| v.to_str().ok())
        != Some(SUBPROTOCOL)
    {
        return Err(Error::RelayUnavailable("falsches Protokoll".into()));
    }
    Ok(ws)
}

/// Antwort auf eine Steuernachricht; unbekannte Felder werden ignoriert
/// (spätere Protokollergänzungen).
#[derive(serde::Deserialize)]
struct Reply {
    ok: bool,
    #[serde(default)]
    error: Option<String>,
}

async fn control(ws: &mut Ws, msg: String) -> Result<()> {
    ws.send(Message::text(msg))
        .await
        .map_err(|_| Error::RelayUnavailable("Verbindung abgebrochen".into()))?;
    let reply = timeout(CONNECT_TIMEOUT, ws.next())
        .await
        .map_err(|_| Error::RelayUnavailable("Zeitüberschreitung".into()))?;
    let Some(Ok(Message::Text(t))) = reply else {
        return Err(Error::RelayUnavailable("keine Antwort".into()));
    };
    if t.len() > MAX_CONTROL {
        return Err(Error::Protocol);
    }
    let r: Reply = serde_json::from_str(t.as_str()).map_err(|_| Error::Protocol)?;
    if r.ok {
        return Ok(());
    }
    Err(match r.error.as_deref() {
        Some("forbidden_target") => Error::RelayRejected("Ziel vom Relay nicht erlaubt"),
        Some("dial_failed") => Error::RelayRejected("Relay erreicht den Server nicht"),
        Some("limit") => Error::RelayUnavailable("zu viele Verbindungen".into()),
        _ => Error::RelayRejected("Anfrage abgelehnt"),
    })
}

// ------------------------------------------------- Konfiguration (Client)

/// Höchstgröße der Antwort von `GET /v1/config` (Inhalt 256 KiB plus Kopf).
const MAX_CONFIG_RESPONSE: usize = 256 * 1024 + 16 * 1024;

/// Pfad des Config-Abrufs zur Tunnel-Adresse (`…/v1/tunnel` → `…/v1/config`).
pub fn config_path(u: &url::Url) -> Result<String> {
    u.path()
        .strip_suffix("/v1/tunnel")
        .map(|p| format!("{p}/v1/config"))
        .ok_or(Error::InvalidInput(
            "Relay-Adresse endet nicht auf /v1/tunnel; Konfiguration nicht abrufbar",
        ))
}

/// Liest Status und Inhalt einer HTTP/1.x-Antwort. Ohne `chunked`
/// (Anfrage ist HTTP/1.0); `Content-Length` wird, wenn vorhanden, beachtet.
pub fn parse_http_response(raw: &[u8]) -> Result<(u16, &[u8])> {
    let end = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or(Error::Protocol)?;
    let head = std::str::from_utf8(&raw[..end]).map_err(|_| Error::Protocol)?;
    let mut lines = head.split("\r\n");
    let status_line = lines.next().ok_or(Error::Protocol)?;
    let mut parts = status_line.split(' ');
    let version = parts.next().unwrap_or("");
    if !version.starts_with("HTTP/1.") {
        return Err(Error::Protocol);
    }
    let status: u16 = parts
        .next()
        .and_then(|c| c.parse().ok())
        .filter(|c| (100..600).contains(c))
        .ok_or(Error::Protocol)?;
    let mut body = &raw[end + 4..];
    for l in lines {
        let Some((k, v)) = l.split_once(':') else {
            continue;
        };
        let (k, v) = (k.trim(), v.trim());
        if k.eq_ignore_ascii_case("transfer-encoding") && !v.eq_ignore_ascii_case("identity") {
            return Err(Error::Protocol);
        }
        if k.eq_ignore_ascii_case("content-length") {
            let n: usize = v.parse().map_err(|_| Error::Protocol)?;
            if n > body.len() {
                return Err(Error::RelayUnavailable("Antwort unvollständig".into()));
            }
            body = &body[..n];
        }
    }
    Ok((status, body))
}

/// Lädt die Client-Konfiguration vom Relay (`GET /v1/config`, PROTOCOL.md
/// des Relays). Gleiche Verbindung und Prüfung wie der Tunnel (TLS mit
/// System-CA und optionalem Pin; `ws://` nur Loopback). Der Inhalt
/// enthält Zugangsdaten und wird nur im Arbeitsspeicher gehalten.
pub async fn fetch_config(cfg: &RelayConfig) -> Result<Zeroizing<Vec<u8>>> {
    let path = config_path(&cfg.url)?;
    let host = cfg.url.host_str().ok_or(Error::Protocol)?;
    let host_header = match cfg.url.port() {
        Some(p) => format!("{host}:{p}"),
        None => host.to_owned(),
    };
    let run = async {
        let mut stream = connect_relay(cfg).await?;
        let req = Zeroizing::new(format!(
            "GET {path} HTTP/1.0\r\nHost: {host_header}\r\nAuthorization: Bearer {}\r\nAccept: application/json\r\nConnection: close\r\n\r\n",
            cfg.token.as_str()
        ));
        stream
            .write_all(req.as_bytes())
            .await
            .map_err(|_| Error::RelayUnavailable("Verbindung abgebrochen".into()))?;
        stream
            .flush()
            .await
            .map_err(|_| Error::RelayUnavailable("Verbindung abgebrochen".into()))?;
        let mut raw = Zeroizing::new(Vec::new());
        let mut buf = [0u8; 8192];
        loop {
            let n = match stream.read(&mut buf).await {
                Ok(0) => break,
                Ok(n) => n,
                // TLS ohne close_notify: Ende wie EOF behandeln, Inhalt prüft
                // Content-Length bzw. der JSON-Parser.
                Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
                Err(_) => return Err(Error::RelayUnavailable("Verbindung abgebrochen".into())),
            };
            if raw.len() + n > MAX_CONFIG_RESPONSE {
                return Err(Error::RelayUnavailable("Antwort zu groß".into()));
            }
            raw.extend_from_slice(&buf[..n]);
        }
        Ok(raw)
    };
    let raw = timeout(CONNECT_TIMEOUT, run)
        .await
        .map_err(|_| Error::RelayUnavailable("Zeitüberschreitung".into()))??;
    let (status, body) = parse_http_response(&raw)?;
    match status {
        200 => Ok(Zeroizing::new(body.to_vec())),
        401 => Err(Error::RelayAuth),
        404 => Err(Error::InvalidInput(
            "Für dieses Token liegt am Relay keine Konfiguration vor",
        )),
        429 => Err(Error::RelayUnavailable("zu viele Fehlversuche".into())),
        n => Err(Error::RelayUnavailable(format!(
            "Konfiguration nicht abrufbar (HTTP {n})"
        ))),
    }
}

/// Prüft Erreichbarkeit und Token (für die Statusanzeige).
pub async fn probe(cfg: &RelayConfig) -> Result<()> {
    let r = probe_candidate(cfg).await;
    record(&r);
    r
}

/// Wie [`probe`], ändert aber die Statusanzeige nicht: zum Prüfen eines
/// neuen Tokens, bevor es übernommen wird (#169). Das aktive bleibt.
pub async fn probe_candidate(cfg: &RelayConfig) -> Result<()> {
    let mut ws = handshake(cfg).await?;
    control(&mut ws, r#"{"v":1,"op":"probe"}"#.to_owned()).await?;
    let _ = ws.close(None).await;
    Ok(())
}

/// Prüft die aktuelle Einstellung (für die Statusanzeige); `Ok(false)` ohne Relay.
pub async fn probe_current() -> Result<bool> {
    match active()? {
        None => Ok(false),
        Some(cfg) => probe(&cfg).await.map(|_| true),
    }
}

/// Öffnet einen Tunnel zu `host:port`. Die Gegenstelle ist ein
/// Byte-Strom; Pings und Rahmen erledigen Hintergrundaufgaben.
pub async fn open(cfg: &RelayConfig, host: &str, port: u16) -> Result<DuplexStream> {
    let r = async {
        let mut ws = handshake(cfg).await?;
        let msg =
            serde_json::json!({ "v": 1, "op": "connect", "host": host, "port": port }).to_string();
        control(&mut ws, msg).await?;
        Ok(ws)
    }
    .await;
    record(&r.as_ref().map(|_| ()).map_err(clone_err));
    let ws = r?;
    let (local, remote) = tokio::io::duplex(MAX_FRAME * 2);
    tokio::spawn(pump(ws, remote));
    Ok(local)
}

fn clone_err(e: &Error) -> Error {
    match e {
        Error::RelayAuth => Error::RelayAuth,
        Error::RelayRejected(m) => Error::RelayRejected(m),
        Error::RelayUnavailable(m) => Error::RelayUnavailable(m.clone()),
        other => Error::RelayUnavailable(other.to_string()),
    }
}

/// Verbindet Tunnel und Byte-Strom; Ende einer Seite beendet beide.
async fn pump(ws: Ws, remote: DuplexStream) {
    let (mut sink, mut stream) = ws.split();
    let (mut rd, mut wr) = tokio::io::split(remote);
    let up = async {
        let mut buf = vec![0u8; MAX_FRAME];
        let mut ping = tokio::time::interval(PING_EVERY);
        ping.tick().await;
        loop {
            tokio::select! {
                n = rd.read(&mut buf) => match n {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if sink.send(Message::binary(buf[..n].to_vec())).await.is_err() {
                            break;
                        }
                    }
                },
                _ = ping.tick() => {
                    if sink.send(Message::Ping(Vec::new().into())).await.is_err() {
                        break;
                    }
                }
            }
        }
        let _ = sink.close().await;
    };
    let down = async {
        while let Some(m) = stream.next().await {
            match m {
                Ok(Message::Binary(b)) => {
                    if wr.write_all(&b).await.is_err() {
                        break;
                    }
                }
                Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_)) => {}
                Ok(Message::Text(_) | Message::Close(_)) | Err(_) => break,
            }
        }
        let _ = wr.shutdown().await;
    };
    tokio::select! {
        _ = up => {},
        _ = down => {},
    }
}

/// TCP-Verbindung zu einem Ziel gemäß Einstellung (für IMAP).
pub async fn connect_tcp(host: &str, port: u16, connect_timeout: Duration) -> Result<Conn> {
    match active()? {
        Some(cfg) => Ok(Box::new(open(&cfg, host, port).await?)),
        None => {
            let tcp = timeout(connect_timeout, TcpStream::connect((host, port)))
                .await
                .map_err(|_| Error::Timeout)?
                .map_err(|_| Error::Connect)?;
            let _ = tcp.set_nodelay(true);
            Ok(Box::new(tcp))
        }
    }
}

// ------------------------------------------------- Lokale Weiterleitung

/// Lokale Weiterleitung (127.0.0.1) zu einem festen Ziel durch den Relay,
/// für Bibliotheken, die selbst verbinden (SMTP über lettre). Endet mit
/// `Drop`; höchstens 8 Verbindungen.
pub struct Forwarder {
    port: u16,
    task: tokio::task::JoinHandle<()>,
}

impl Forwarder {
    pub async fn start(cfg: Arc<RelayConfig>, host: &str, port: u16) -> Result<Forwarder> {
        let l = TcpListener::bind(("127.0.0.1", 0))
            .await
            .map_err(|_| Error::Connect)?;
        let local = l.local_addr().map_err(|_| Error::Connect)?.port();
        let host = host.to_owned();
        let task = tokio::spawn(async move {
            for _ in 0..8 {
                let Ok((mut c, peer)) = l.accept().await else {
                    return;
                };
                if !peer.ip().is_loopback() {
                    continue;
                }
                let cfg = cfg.clone();
                let host = host.clone();
                tokio::spawn(async move {
                    if let Ok(mut t) = open(&cfg, &host, port).await {
                        let _ = tokio::io::copy_bidirectional(&mut c, &mut t).await;
                    }
                });
            }
        });
        Ok(Forwarder { port: local, task })
    }

    pub fn port(&self) -> u16 {
        self.port
    }
}

impl Drop for Forwarder {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Weiterleitung, falls ein Relay eingestellt ist (sonst `None`).
pub async fn forwarder(host: &str, port: u16) -> Result<Option<Forwarder>> {
    match active()? {
        None => Ok(None),
        Some(cfg) => Forwarder::start(cfg, host, port).await.map(Some),
    }
}

// ----------------------------------------------------- Lokaler HTTP-Proxy

struct Proxy {
    url: String,
    user: String,
    pass: Zeroizing<String>,
    stop: tokio::sync::watch::Sender<bool>,
}

static PROXY: Mutex<Option<Proxy>> = Mutex::new(None);

fn stop_proxy() {
    if let Some(p) = PROXY.lock().unwrap_or_else(|e| e.into_inner()).take() {
        let _ = p.stop.send(true);
    }
}

fn random_hex(n: usize) -> Result<String> {
    let mut b = vec![0u8; n];
    getrandom::fill(&mut b).map_err(|_| Error::Encryption)?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

async fn proxy_conn(mut c: TcpStream, cfg: Arc<RelayConfig>, auth: Arc<String>) {
    let mut head = Vec::with_capacity(1024);
    let mut byte = [0u8; 1];
    let read_head = async {
        while !head.ends_with(b"\r\n\r\n") {
            if head.len() > 8 * 1024 || c.read(&mut byte).await.ok()? == 0 {
                return None;
            }
            head.push(byte[0]);
        }
        Some(())
    };
    if timeout(Duration::from_secs(10), read_head)
        .await
        .ok()
        .flatten()
        .is_none()
    {
        return;
    }
    let text = String::from_utf8_lossy(&head);
    let mut lines = text.split("\r\n");
    let first = lines.next().unwrap_or("");
    let mut parts = first.split(' ');
    let (Some("CONNECT"), Some(target)) = (parts.next(), parts.next()) else {
        let _ = c
            .write_all(b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\n\r\n")
            .await;
        return;
    };
    let given = lines
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("proxy-authorization"))
        .map(|(_, v)| v.trim().to_owned())
        .unwrap_or_default();
    if !subtle_eq(given.as_bytes(), auth.as_bytes()) {
        let _ = c
            .write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"smc\"\r\nContent-Length: 0\r\n\r\n")
            .await;
        return;
    }
    let Some((host, port)) = target.rsplit_once(':').and_then(|(h, p)| {
        Some((
            h.trim_start_matches('[').trim_end_matches(']').to_owned(),
            p.parse::<u16>().ok()?,
        ))
    }) else {
        let _ = c
            .write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n")
            .await;
        return;
    };
    match open(&cfg, &host, port).await {
        Ok(mut t) => {
            if c.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                .await
                .is_ok()
            {
                let _ = tokio::io::copy_bidirectional(&mut c, &mut t).await;
            }
        }
        Err(_) => {
            let _ = c
                .write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n")
                .await;
        }
    }
}

/// Vergleich in konstanter Zeit (gleiche Länge vorausgesetzt).
fn subtle_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Startet den lokalen Proxy bei Bedarf. Er läuft in einem eigenen Thread
/// mit eigener Laufzeit (unabhängig davon, wo der HTTP-Client entsteht)
/// und endet, sobald die Einstellung wechselt.
fn proxy_for(cfg: Arc<RelayConfig>) -> Result<(String, String, Zeroizing<String>)> {
    let mut slot = PROXY.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(p) = slot.as_ref() {
        return Ok((p.url.clone(), p.user.clone(), p.pass.clone()));
    }
    let std_listener = std::net::TcpListener::bind(("127.0.0.1", 0)).map_err(|_| Error::Connect)?;
    std_listener
        .set_nonblocking(true)
        .map_err(|_| Error::Connect)?;
    let port = std_listener
        .local_addr()
        .map_err(|_| Error::Connect)?
        .port();
    let user = random_hex(8)?;
    let pass = Zeroizing::new(random_hex(16)?);
    let auth = Arc::new(format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(format!("{user}:{}", pass.as_str()))
    ));
    let (stop, mut stopped) = tokio::sync::watch::channel(false);
    std::thread::Builder::new()
        .name("smc-relay-proxy".into())
        .spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            rt.block_on(async move {
                let Ok(l) = TcpListener::from_std(std_listener) else {
                    return;
                };
                loop {
                    tokio::select! {
                        _ = stopped.changed() => return,
                        a = l.accept() => {
                            let Ok((c, peer)) = a else { return };
                            if peer.ip().is_loopback() {
                                tokio::spawn(proxy_conn(c, cfg.clone(), auth.clone()));
                            }
                        }
                    }
                }
            });
        })
        .map_err(|_| Error::Connect)?;
    let url = format!("http://127.0.0.1:{port}");
    *slot = Some(Proxy {
        url: url.clone(),
        user: user.clone(),
        pass: pass.clone(),
        stop,
    });
    Ok((url, user, pass))
}

/// Adresse des laufenden lokalen Proxys (ohne Zugangsdaten), zur Diagnose.
pub fn proxy_address() -> Option<String> {
    PROXY
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map(|p| p.url.clone())
}

/// reqwest-Builder gemäß Einstellung: mit Relay über den lokalen Proxy
/// (Systemproxys werden dann nicht verwendet), sonst unverändert.
pub fn http_builder(builder: reqwest::ClientBuilder) -> Result<reqwest::ClientBuilder> {
    match active()? {
        None => Ok(builder),
        Some(cfg) => {
            let (url, user, pass) = proxy_for(cfg)?;
            let p = reqwest::Proxy::all(&url)
                .map_err(|_| Error::Connect)?
                .basic_auth(&user, pass.as_str());
            Ok(builder.no_proxy().proxy(p))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adresse_token_pin() {
        assert_eq!(
            parse_url("wss://relay.example.org").unwrap().as_str(),
            "wss://relay.example.org/v1/tunnel"
        );
        assert_eq!(
            parse_url("wss://relay.example.org:8443/x")
                .unwrap()
                .as_str(),
            "wss://relay.example.org:8443/x"
        );
        assert_eq!(
            parse_url("relay.example.org").unwrap().as_str(),
            "wss://relay.example.org/v1/tunnel"
        );
        for ok in [
            "ws://127.0.0.1:8080",
            "ws://localhost:8080",
            "ws://[::1]:8080",
            "ws://127.0.0.2",
        ] {
            assert_eq!(parse_url(ok).unwrap().scheme(), "ws", "{ok}");
        }
        for bad in [
            "ws://relay.example.org",
            "ws://10.0.0.1:8080",
            "ws://192.168.1.2",
            "ws://localhost.example.org",
        ] {
            assert!(parse_url(bad).is_err(), "{bad}");
        }
        for bad in [
            "ws://relay.example.org",
            "https://relay.example.org",
            "wss://u:p@relay.example.org",
            "wss://relay.example.org/?a=1",
            "wss://relay.example.org/#x",
            "",
        ] {
            assert!(parse_url(bad).is_err(), "{bad}");
        }
        assert!(check_token(&"a".repeat(19)).is_err());
        assert!(check_token(&"a b".repeat(10)).is_err());
        assert!(check_token(&"a".repeat(43)).is_ok());
        let hex = "ab".repeat(32);
        assert_eq!(parse_pin(&hex).unwrap(), [0xab; 32]);
        let b64 = base64::engine::general_purpose::STANDARD.encode([7u8; 32]);
        assert_eq!(parse_pin(&format!("sha256/{b64}")).unwrap(), [7; 32]);
        assert!(parse_pin("abc").is_err());
        assert!(parse_pin(&"zz".repeat(32)).is_err());
    }

    #[test]
    fn konstanter_vergleich() {
        assert!(subtle_eq(b"abc", b"abc"));
        assert!(!subtle_eq(b"abc", b"abd"));
        assert!(!subtle_eq(b"abc", b"abcd"));
    }

    #[test]
    fn debug_ohne_token() {
        let c = RelayConfig::new(
            "wss://relay.example.org",
            &"t".repeat(43),
            None,
            Trust::Platform,
        )
        .unwrap();
        assert!(!format!("{c:?}").contains("ttttt"));
    }
}
