//! Nachgestellter HTTPS-Server (HTTP/1.1, je Verbindung eine Anfrage) für
//! WKD, die VKS-Schnittstelle eines Schlüsselservers sowie CalDAV/CardDAV.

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
    /// Zusätzliche Kopfzeilen (z. B. `ETag`, `Location`).
    pub headers: Vec<(String, String)>,
}

impl Reply {
    pub fn ok(content_type: &str, body: impl Into<Vec<u8>>) -> Reply {
        Reply {
            status: 200,
            content_type: content_type.into(),
            body: body.into(),
            headers: Vec::new(),
        }
    }
    /// WebDAV-Antwort `207 Multi-Status`.
    pub fn multistatus(body: &str) -> Reply {
        Reply {
            status: 207,
            content_type: "application/xml; charset=utf-8".into(),
            body: body.as_bytes().to_vec(),
            headers: Vec::new(),
        }
    }
    pub fn header(mut self, name: &str, value: &str) -> Reply {
        self.headers.push((name.into(), value.into()));
        self
    }
    pub fn status(status: u16) -> Reply {
        Reply {
            status,
            content_type: "text/plain".into(),
            body: Vec::new(),
            headers: Vec::new(),
        }
    }
}

/// Empfangene Anfrage.
#[derive(Clone, Debug)]
pub struct Request {
    pub method: String,
    /// Pfad samt Query.
    pub target: String,
    /// Kopfzeilen (Namen in Kleinbuchstaben).
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

#[derive(Default)]
pub struct Routes {
    /// "METHODE Ziel" → Antwort; unbekannte Ziele: 404.
    pub map: HashMap<String, Reply>,
    pub log: Vec<Request>,
    /// Verlangt Digest-Anmeldung (MD5, qop=auth) wie z. B. all-inkl.
    pub digest: Option<Digest>,
}

/// Digest-Anmeldung des nachgestellten Servers.
#[derive(Clone, Debug)]
pub struct Digest {
    pub realm: String,
    pub username: String,
    pub password: String,
    /// Aktuelle Nonce; `rotate_after`: nach so vielen erfolgreichen
    /// Anfragen gilt sie als abgelaufen (Antwort 401 mit `stale=true`).
    pub nonce: String,
    pub rotate_after: Option<u32>,
    pub ok_count: u32,
}

impl Digest {
    pub fn new(username: &str, password: &str) -> Digest {
        Digest {
            realm: "TestDav".into(),
            username: username.into(),
            password: password.into(),
            nonce: "n0nce-1".into(),
            rotate_after: None,
            ok_count: 0,
        }
    }

    fn challenge(&self, stale: bool) -> String {
        format!(
            "Digest realm=\"{}\",qop=\"auth\",nonce=\"{}\",opaque=\"0p4que\"{}",
            self.realm,
            self.nonce,
            if stale { ",stale=true" } else { "" }
        )
    }

    /// Prüft `Authorization: Digest …` wie ein Server. `Err(stale)`.
    fn check(&mut self, method: &str, target: &str, auth: Option<&str>) -> Result<(), bool> {
        let Some(rest) = auth.and_then(|a| a.strip_prefix("Digest ")) else {
            return Err(false);
        };
        let p = params(rest);
        let get = |k: &str| p.get(k).map(String::as_str).unwrap_or("");
        let h = |s: String| {
            use md5::Digest as _;
            let mut x = md5::Md5::new();
            x.update(s.as_bytes());
            x.finalize()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        };
        let ha1 = h(format!(
            "{}:{}:{}",
            self.username, self.realm, self.password
        ));
        let ha2 = h(format!("{method}:{}", get("uri")));
        let want = h(format!(
            "{ha1}:{}:{}:{}:{}:{ha2}",
            get("nonce"),
            get("nc"),
            get("cnonce"),
            get("qop")
        ));
        if get("username") != self.username
            || get("realm") != self.realm
            || get("uri") != target
            || get("qop") != "auth"
            || get("response") != want
        {
            return Err(false);
        }
        if get("nonce") != self.nonce {
            return Err(true);
        }
        self.ok_count += 1;
        if self.rotate_after.is_some_and(|n| self.ok_count >= n) {
            self.nonce = format!("n0nce-{}", self.ok_count + 1);
            self.rotate_after = None;
        }
        Ok(())
    }
}

/// Parameter einer Digest-Kopfzeile (`k="v", k=v`).
fn params(s: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let mut rest = s.trim();
    while let Some((k, r)) = rest.split_once('=') {
        let k = k.trim().trim_start_matches(',').trim().to_ascii_lowercase();
        let r = r.trim_start();
        let (v, r) = if let Some(q) = r.strip_prefix('"') {
            let end = q.find('"').unwrap_or(q.len());
            (q[..end].to_owned(), &q[(end + 1).min(q.len())..])
        } else {
            let end = r.find(',').unwrap_or(r.len());
            (r[..end].trim().to_owned(), &r[end..])
        };
        out.insert(k, v);
        rest = r.trim_start_matches(',').trim();
    }
    out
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
    pub fn port(&self) -> u16 {
        self.addr.port()
    }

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

    /// Antwort nur für Anfragen mit `If-Match: <etag>` (Vorrang vor `route`);
    /// bildet bedingtes Schreiben eines DAV-Servers nach.
    pub fn route_if_match(&self, method: &str, target: &str, etag: &str, reply: Reply) {
        self.routes
            .lock()
            .unwrap()
            .map
            .insert(format!("{method} {target}#{etag}"), reply);
    }

    /// Antwort nur für Anfragen, deren Inhalt `needle` enthält (Vorrang vor
    /// `route`); trennt z. B. `sync-collection` von Multiget (beide REPORT).
    pub fn route_body(&self, method: &str, target: &str, needle: &str, reply: Reply) {
        self.routes
            .lock()
            .unwrap()
            .map
            .insert(format!("{method} {target}~{needle}"), reply);
    }

    pub fn requests(&self) -> Vec<Request> {
        self.routes.lock().unwrap().log.clone()
    }

    /// Ab jetzt Digest-Anmeldung verlangen (Basic wird mit 401 abgelehnt).
    pub fn require_digest(&self, d: Digest) {
        self.routes.lock().unwrap().digest = Some(d);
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
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_owned()))
        .collect();
    let len: usize = headers
        .iter()
        .find(|(k, _)| k == "content-length")
        .and_then(|(_, v)| v.parse().ok())
        .unwrap_or(0);
    let mut body = vec![0u8; len.min(4 * 1024 * 1024)];
    s.read_exact(&mut body).await?;
    let if_match = headers
        .iter()
        .find(|(k, _)| k == "if-match")
        .map(|(_, v)| v.clone());
    let body_text = String::from_utf8_lossy(&body).into_owned();
    let reply = {
        let mut r = routes.lock().unwrap();
        let auth = headers
            .iter()
            .find(|(k, _)| k == "authorization")
            .map(|(_, v)| v.clone());
        r.log.push(Request {
            method: method.clone(),
            target: target.clone(),
            headers,
            body,
        });
        let denied = r.digest.as_mut().and_then(|d| {
            d.check(&method, &target, auth.as_deref())
                .err()
                .map(|stale| d.challenge(stale))
        });
        denied
            .map(|ch| Reply::status(401).header("WWW-Authenticate", &ch))
            .unwrap_or_else(|| {
                let prefix = format!("{method} {target}~");
                let by_body = r
                    .map
                    .iter()
                    .filter_map(|(k, v)| k.strip_prefix(&prefix).map(|n| (n, v)))
                    .find(|(n, _)| body_text.contains(*n))
                    .map(|(_, v)| v.clone());
                by_body
                    .or_else(|| {
                        if_match.and_then(|e| r.map.get(&format!("{method} {target}#{e}")).cloned())
                    })
                    .or_else(|| r.map.get(&format!("{method} {target}")).cloned())
                    .unwrap_or_else(|| Reply::status(404))
            })
    };
    let mut extra = String::new();
    for (k, v) in &reply.headers {
        extra.push_str(&format!("{k}: {v}\r\n"));
    }
    let mut out = format!(
        "HTTP/1.1 {} X\r\nContent-Type: {}\r\nContent-Length: {}\r\n{extra}Connection: close\r\n\r\n",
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
