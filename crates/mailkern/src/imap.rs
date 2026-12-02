//! IMAP-Verbindung mit striktem TLS.
//!
//! STARTTLS wird selbst ausgehandelt: Die Klartextphase liest byteweise ohne
//! Puffer. Damit kann nichts, was der Server (oder ein Angreifer) nach der
//! STARTTLS-Bestätigung unverschlüsselt sendet, in die verschlüsselte Sitzung
//! gelangen (Schutz vor STARTTLS-Command-Injection). Die Anmeldung wird erst
//! nach erfolgreichem TLS-Handshake gesendet.

use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;

use crate::account::{Security, Server};
use crate::error::{Error, Result};
use crate::tls::{self, Trust};

pub type ImapSession = async_imap::Session<TlsStream<TcpStream>>;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const STEP_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_LINE: usize = 8 * 1024;

async fn step<T>(f: impl Future<Output = T>) -> Result<T> {
    timeout(STEP_TIMEOUT, f).await.map_err(|_| Error::Timeout)
}

/// Baut eine angemeldete IMAP-Sitzung auf.
pub async fn connect(
    server: &Server,
    username: &str,
    password: &str,
    trust: &Trust,
) -> Result<ImapSession> {
    let tcp = timeout(
        CONNECT_TIMEOUT,
        TcpStream::connect((server.host.as_str(), server.port)),
    )
    .await
    .map_err(|_| Error::Timeout)?
    .map_err(|_| Error::Connect)?;
    let _ = tcp.set_nodelay(true);

    let tls_stream = match server.security {
        Security::Tls => {
            let s = handshake(tcp, &server.host, trust).await?;
            let mut client = async_imap::Client::new(s);
            // Begrüßung muss ein OK sein (kein BYE, kein PREAUTH).
            let greeting = step(client.read_response())
                .await?
                .map_err(|_| Error::Protocol)?
                .ok_or(Error::Protocol)?;
            if !greeting_ok(greeting.parsed()) {
                return Err(Error::Protocol);
            }
            client.into_inner()
        }
        Security::StartTls => {
            let tcp = starttls(tcp).await?;
            handshake(tcp, &server.host, trust).await?
        }
    };

    let client = async_imap::Client::new(tls_stream);
    match step(client.login(username, password)).await? {
        Ok(session) => Ok(session),
        Err((async_imap::error::Error::No(_), _)) => Err(Error::LoginRejected),
        Err((async_imap::error::Error::Bad(_), _)) => Err(Error::LoginRejected),
        Err(_) => Err(Error::Protocol),
    }
}

fn greeting_ok(resp: &async_imap::imap_proto::Response<'_>) -> bool {
    use async_imap::imap_proto::{Response, Status};
    matches!(
        resp,
        Response::Data {
            status: Status::Ok,
            ..
        }
    )
}

async fn handshake(tcp: TcpStream, host: &str, trust: &Trust) -> Result<TlsStream<TcpStream>> {
    let connector = TlsConnector::from(tls::client_config(trust)?);
    let name = tls::server_name(host)?;
    step(connector.connect(name, tcp))
        .await?
        .map_err(|e| tls::classify(&e))
}

/// Klartextphase bis zur STARTTLS-Bestätigung.
async fn starttls(mut tcp: TcpStream) -> Result<TcpStream> {
    let greeting = read_line(&mut tcp).await?;
    // PREAUTH ohne TLS hieße: Sitzung ohne Verschlüsselung. Abbruch.
    if !greeting.starts_with("* OK") {
        return Err(Error::Protocol);
    }
    step(tcp.write_all(b"a0 STARTTLS\r\n"))
        .await?
        .map_err(|_| Error::Connect)?;
    loop {
        let line = read_line(&mut tcp).await?;
        if line.starts_with("* ") {
            continue; // unmarkierte Zusatzinfos, z. B. CAPABILITY
        }
        if let Some(rest) = line.strip_prefix("a0 ") {
            if rest.len() >= 2 && rest[..2].eq_ignore_ascii_case("OK") {
                return Ok(tcp);
            }
            return Err(Error::StartTlsUnavailable);
        }
        return Err(Error::Protocol);
    }
}

/// Liest eine Zeile byteweise, ohne darüber hinaus zu lesen.
async fn read_line(tcp: &mut TcpStream) -> Result<String> {
    let mut buf = Vec::with_capacity(128);
    loop {
        let mut b = [0u8; 1];
        let n = step(tcp.read(&mut b)).await?.map_err(|_| Error::Connect)?;
        if n == 0 {
            return Err(Error::Protocol);
        }
        buf.push(b[0]);
        if buf.ends_with(b"\r\n") {
            buf.truncate(buf.len() - 2);
            return String::from_utf8(buf).map_err(|_| Error::Protocol);
        }
        if buf.len() > MAX_LINE {
            return Err(Error::Protocol);
        }
    }
}
