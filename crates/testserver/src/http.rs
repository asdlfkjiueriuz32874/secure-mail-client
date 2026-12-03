//! Nachgestellter HTTPS-Server (HTTP/1.1, je Verbindung eine Anfrage) für
//! WKD und die VKS-Schnittstelle eines Schlüsselservers.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use rustls::ServerConfig;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

/// Antwort: Status, Content-Type, Inhalt.
#[derive(Clone, Debug)]
pub struct Reply {
    pub status: u16,
    pub content_type: String,
    pub body: Vec<u8>,
}

impl Reply {
    pub fn ok(content_type: &str, body: impl Into<Vec<u8>>) -> Reply {
        Reply {
            status: 200,
            content_type: content_type.into(),
            body: body.into(),
        }
    }
    pub fn status(status: u16) -> Reply {
        Reply {
            status,
            content_type: "text/plain".into(),
            body: Vec::new(),
        }
    }
}

/// Empfangene Anfrage.
#[derive(Clone, Debug)]
pub struct Request {
    pub method: String,
    /// Pfad samt Query.
    pub target: String,
    pub body: Vec<u8>,
}

#[derive(Default)]
pub struct Routes {
    /// "METHODE Ziel" → Antwort; unbekannte Ziele: 404.
    pub map: HashMap<String, Reply>,
    pub log: Vec<Request>,
}

pub type SharedRoutes = Arc<Mutex<Routes>>;

pub struct HttpServer {
    pub addr: SocketAddr,
    pub routes: SharedRoutes,
}

impl HttpServer {
    pub async fn start(tls: Arc<ServerConfig>) -> HttpServer {
        let listener = TcpListener::bind((super::HOST, 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let routes: SharedRoutes = Default::default();
        let r2 = Arc::clone(&routes);
        let acceptor = TlsAcceptor::from(tls);
        tokio::spawn(async move {
            loop {
                let Ok((tcp, _)) = listener.accept().await else {
                    return;
                };
                let acceptor = acceptor.clone();
                let routes = Arc::clone(&r2);
                tokio::spawn(async move {
                    let Ok(mut s) = acceptor.accept(tcp).await else {
                        return;
                    };
                    let _ = serve(&mut s, &routes).await;
                });
            }
        });
        HttpServer { addr, routes }
    }

    /// Basis-URL, z. B. `https://localhost:1234`.
    pub fn base(&self) -> String {
        format!("https://{}:{}", super::HOST, self.addr.port())
    }

    pub fn route(&self, method: &str, target: &str, reply: Reply) {
        self.routes
            .lock()
            .unwrap()
            .map
            .insert(format!("{method} {target}"), reply);
    }

    pub fn requests(&self) -> Vec<Request> {
        self.routes.lock().unwrap().log.clone()
    }
}

async fn serve<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
    s: &mut S,
    routes: &SharedRoutes,
) -> std::io::Result<()> {
    // Kopf lesen.
    let mut head = Vec::new();
    let mut b = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if s.read(&mut b).await? == 0 || head.len() > 64 * 1024 {
            return Ok(());
        }
        head.push(b[0]);
    }
    let text = String::from_utf8_lossy(&head).into_owned();
    let mut lines = text.split("\r\n");
    let mut first = lines.next().unwrap_or("").split(' ');
    let method = first.next().unwrap_or("").to_owned();
    let target = first.next().unwrap_or("").to_owned();
    let len: usize = lines
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.trim().parse().ok())
        .unwrap_or(0);
    let mut body = vec![0u8; len.min(4 * 1024 * 1024)];
    s.read_exact(&mut body).await?;
    let reply = {
        let mut r = routes.lock().unwrap();
        r.log.push(Request {
            method: method.clone(),
            target: target.clone(),
            body,
        });
        r.map
            .get(&format!("{method} {target}"))
            .cloned()
            .unwrap_or_else(|| Reply::status(404))
    };
    let mut out = format!(
        "HTTP/1.1 {} X\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        reply.status,
        reply.content_type,
        reply.body.len()
    )
    .into_bytes();
    out.extend_from_slice(&reply.body);
    s.write_all(&out).await?;
    s.shutdown().await?;
    Ok(())
}
