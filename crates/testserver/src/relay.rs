//! Nachgestellter Relay nach `smc-relay.v1` (siehe secure-mail-relay,
//! `PROTOCOL.md`), nur so weit, wie die Client-Tests es brauchen.
//!
//! Anders als der echte Relay erlaubt er Ziele auf `localhost`, damit die
//! übrigen Testserver erreichbar sind. Gesperrte Ziele werden über
//! `forbidden_ports` nachgestellt. Er protokolliert jedes angefragte Ziel.

use std::sync::{Arc, Mutex};

use futures::{SinkExt, StreamExt};
use rustls::ServerConfig;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsAcceptor;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::{HeaderValue, StatusCode};

pub const SUBPROTOCOL: &str = "smc-relay.v1";

pub struct Config {
    /// `None`: ohne TLS (`ws://`, wie der Go-Relay auf Loopback).
    pub tls: Option<Arc<ServerConfig>>,
    pub token: String,
    /// Ziele mit diesen Ports werden mit `forbidden_target` abgelehnt.
    pub forbidden_ports: Vec<u16>,
}

#[derive(Default)]
pub struct Log {
    /// Angefragte Ziele (`host:port`).
    pub targets: Vec<String>,
    /// Anzahl erfolgreicher Anmeldungen (Tunnel und Probe).
    pub sessions: usize,
    /// Abgelehnte Anmeldungen.
    pub rejected: usize,
}

pub struct RelayServer {
    port: u16,
    scheme: &'static str,
    log: Arc<Mutex<Log>>,
    task: tokio::task::JoinHandle<()>,
}

impl RelayServer {
    pub async fn start(cfg: Config) -> RelayServer {
        let plain = cfg.tls.is_none();
        let l = TcpListener::bind((crate::HOST, 0)).await.unwrap();
        let port = l.local_addr().unwrap().port();
        let log = Arc::new(Mutex::new(Log::default()));
        let acceptor = cfg.tls.clone().map(TlsAcceptor::from);
        let cfg = Arc::new(cfg);
        let log2 = log.clone();
        let task = tokio::spawn(async move {
            loop {
                let Ok((tcp, _)) = l.accept().await else {
                    return;
                };
                let (acceptor, cfg, log) = (acceptor.clone(), cfg.clone(), log2.clone());
                tokio::spawn(async move {
                    match acceptor {
                        Some(a) => {
                            if let Ok(tls) = a.accept(tcp).await {
                                handle(tls, &cfg, &log).await;
                            }
                        }
                        None => handle(tcp, &cfg, &log).await,
                    }
                });
            }
        });
        RelayServer {
            port,
            log,
            task,
            scheme: if plain { "ws" } else { "wss" },
        }
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn url(&self) -> String {
        format!("{}://{}:{}/v1/tunnel", self.scheme, crate::HOST, self.port)
    }

    pub fn targets(&self) -> Vec<String> {
        self.log.lock().unwrap().targets.clone()
    }

    pub fn sessions(&self) -> usize {
        self.log.lock().unwrap().sessions
    }

    pub fn rejected(&self) -> usize {
        self.log.lock().unwrap().rejected
    }
}

impl Drop for RelayServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Antwort wie der echte Relay (`{"ok":true}` bzw. mit `error`).
fn reply(ok: bool, error: Option<&str>) -> Message {
    let v = match error {
        Some(e) => serde_json::json!({ "ok": ok, "error": e }),
        None => serde_json::json!({ "ok": ok }),
    };
    Message::text(v.to_string())
}

async fn handle<S>(stream: S, cfg: &Config, log: &Mutex<Log>)
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let expected = format!("Bearer {}", cfg.token);
    let check = |req: &Request, mut resp: Response| -> Result<Response, ErrorResponse> {
        let auth = req
            .headers()
            .get("Authorization")
            .and_then(|v| v.to_str().ok());
        let proto = req
            .headers()
            .get("Sec-WebSocket-Protocol")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if auth != Some(expected.as_str()) || req.uri().path() != "/v1/tunnel" {
            let mut e = ErrorResponse::new(None);
            *e.status_mut() = StatusCode::UNAUTHORIZED;
            return Err(e);
        }
        if !proto.split(',').any(|p| p.trim() == SUBPROTOCOL) {
            let mut e = ErrorResponse::new(None);
            *e.status_mut() = StatusCode::BAD_REQUEST;
            return Err(e);
        }
        resp.headers_mut().insert(
            "Sec-WebSocket-Protocol",
            HeaderValue::from_static(SUBPROTOCOL),
        );
        Ok(resp)
    };
    let mut ws = match tokio_tungstenite::accept_hdr_async(stream, check).await {
        Ok(ws) => ws,
        Err(_) => {
            log.lock().unwrap().rejected += 1;
            return;
        }
    };
    log.lock().unwrap().sessions += 1;
    let Some(Ok(Message::Text(t))) = ws.next().await else {
        return;
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(t.as_str()) else {
        return;
    };
    match v["op"].as_str() {
        Some("probe") => {
            let _ = ws.send(reply(true, None)).await;
            let _ = ws.close(None).await;
        }
        Some("connect") => {
            let host = v["host"].as_str().unwrap_or("").to_owned();
            let port = v["port"].as_u64().unwrap_or(0) as u16;
            log.lock().unwrap().targets.push(format!("{host}:{port}"));
            if cfg.forbidden_ports.contains(&port) {
                let _ = ws.send(reply(false, Some("forbidden_target"))).await;
                return;
            }
            let Ok(tcp) = TcpStream::connect((host.as_str(), port)).await else {
                let _ = ws.send(reply(false, Some("dial_failed"))).await;
                return;
            };
            if ws.send(reply(true, None)).await.is_err() {
                return;
            }
            bridge(ws, tcp).await;
        }
        _ => {
            let _ = ws.send(reply(false, Some("bad_request"))).await;
        }
    }
}

async fn bridge<S>(ws: tokio_tungstenite::WebSocketStream<S>, tcp: TcpStream)
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let (mut sink, mut stream) = ws.split();
    let (mut rd, mut wr) = tcp.into_split();
    let up = async {
        while let Some(Ok(m)) = stream.next().await {
            match m {
                Message::Binary(b) => {
                    if wr.write_all(&b).await.is_err() {
                        break;
                    }
                }
                Message::Close(_) | Message::Text(_) => break,
                _ => {}
            }
        }
        let _ = wr.shutdown().await;
    };
    let down = async {
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            match rd.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if sink.send(Message::binary(buf[..n].to_vec())).await.is_err() {
                        break;
                    }
                }
            }
        }
        let _ = sink.close().await;
    };
    tokio::select! {
        _ = up => {},
        _ = down => {},
    }
}
