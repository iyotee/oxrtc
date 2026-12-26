//! RTSP carried inside another protocol: the connection retina is handed for an
//! `rtsp+ws://`, `rtsps+ws://`, `rtsp+http://` or `rtsps+http://` source
//! (MediaMTX's names, gortsplib's tunnels) and for go2rtc's
//! `#transport=ws://...`.
//!
//! The codecs are `oxrtc-rtsp-tunnel`'s; this module opens the connection(s)
//! (over TLS for `rtsps` and `wss`), asks for the tunnel, answers the server's
//! `401` with what the URL's user information allows (Digest when it is
//! offered, Basic else: never sent before it is asked for), and gives retina
//! the end of an in-memory pipe that behaves as the plain connection it would
//! have opened. A redirect is an error, never followed: a tunnel goes to the
//! host the source names and to no other. retina asks the connector again for
//! the fresh connection of a background TEARDOWN, which opens a tunnel again.

use std::fmt;
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use http_auth::{PasswordClient, PasswordParams};
use oxrtc_rtsp_tunnel::head::{Expect, Head, Start, parse_head};
use oxrtc_rtsp_tunnel::quicktime::{self, ClientTunnel, Half};
use oxrtc_rtsp_tunnel::{pump, pump_http, websocket};
use retina::client::{ConnectedStream, Connector, Credentials};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use url::Url;

use crate::tls::TlsConnector;

/// The subprotocol `rtsp+ws://` offers, as gortsplib does (the ONVIF streaming
/// specification names it).
pub(crate) const PROTOCOL_ONVIF: &str = websocket::PROTOCOL_ONVIF;

/// The subprotocol `#transport=ws://` offers, as go2rtc does: Axis cameras ask
/// for it.
pub(crate) const PROTOCOL_BINARY: &str = websocket::PROTOCOL_BINARY;

/// The share of a source's stall timeout opening a tunnel may take (as TLS's).
const OPEN_SHARE_PERCENT: u32 = 80;

/// Which tunnel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// RFC 6455, with this subprotocol.
    WebSocket { protocol: &'static str },
    /// Apple's QuickTime tunnel: a `GET` down, a base64 `POST` up.
    Http,
}

/// Where and how a source's tunnel is opened, decided without any I/O.
#[derive(Clone)]
pub(crate) struct TunnelTarget {
    pub(crate) kind: Kind,
    /// TLS under the tunnel (`rtsps+...`, `wss://`).
    pub(crate) tls: bool,
    /// The host dialled, without brackets.
    pub(crate) host: String,
    pub(crate) port: u16,
    /// The request target (path and query) of the tunnel's HTTP requests.
    pub(crate) target: String,
    /// What the tunnel's own HTTP asks for if the server challenges it.
    pub(crate) creds: Option<Credentials>,
}

impl TunnelTarget {
    /// The transport's name in a listing: `ws` or `http`.
    pub(crate) fn name(&self) -> &'static str {
        match self.kind {
            Kind::WebSocket { .. } => "ws",
            Kind::Http => "http",
        }
    }

    /// The `Host` header: the port is left out only when it is HTTP's own.
    fn host_header(&self) -> String {
        let host = if self.host.contains(':') { format!("[{}]", self.host) } else { self.host.clone() };
        match (self.port, self.tls) {
            (80, false) | (443, true) => host,
            (port, _) => format!("{host}:{port}"),
        }
    }
}

impl fmt::Debug for TunnelTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The credentials and the request target (it may carry a token) are never printed.
        f.debug_struct("TunnelTarget")
            .field("kind", &self.kind)
            .field("tls", &self.tls)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("creds", &self.creds.as_ref().map(|_| "***"))
            .finish_non_exhaustive()
    }
}

/// Opens the tunnels of one camera.
pub(crate) struct TunnelConnector {
    target: TunnelTarget,
    /// The TLS under the tunnel, for `rtsps+...` and `wss`.
    secure: Option<Arc<TlsConnector>>,
    user_agent: String,
    budget: Duration,
}

/// What asking for a tunnel's first connection got.
struct Answer {
    conn: ConnectedStream,
    head: Head,
    /// What was read beyond the head.
    rest: Vec<u8>,
    /// The authentication the server asked for, to carry on with.
    auth: Option<PasswordClient>,
}

impl TunnelConnector {
    pub(crate) fn new(
        target: TunnelTarget,
        secure: Option<Arc<TlsConnector>>,
        user_agent: String,
        stall_timeout: Duration,
    ) -> Self {
        Self { target, secure, user_agent, budget: stall_timeout * OPEN_SHARE_PERCENT / 100 }
    }

    async fn open(&self) -> Result<ConnectedStream, String> {
        let seconds = self.budget.as_secs().max(1);
        match tokio::time::timeout(self.budget, self.open_within()).await {
            Ok(opened) => opened,
            Err(_) => Err(format!("the tunnel was not open within {seconds}s")),
        }
    }

    async fn open_within(&self) -> Result<ConnectedStream, String> {
        match self.target.kind {
            Kind::WebSocket { protocol } => self.open_websocket(protocol).await,
            Kind::Http => self.open_http().await,
        }
    }

    /// One connection to the tunnel's host: TCP, then TLS when it is asked for.
    async fn dial(&self) -> Result<ConnectedStream, String> {
        let TunnelTarget { host, port, .. } = &self.target;
        match &self.secure {
            Some(tls) => tls.dial(host, *port).await,
            None => {
                let tcp = oxrtc_net::connect(host, *port, self.budget).await?;
                let _ = tcp.set_nodelay(true);
                let (local_addr, peer_addr) =
                    tcp.local_addr().and_then(|l| tcp.peer_addr().map(|p| (l, p))).map_err(|e| e.to_string())?;
                Ok(ConnectedStream { stream: Box::new(tcp), local_addr, peer_addr })
            }
        }
    }

    /// Writes the request `write` makes (given the `Authorization` value when
    /// there is one) on a fresh connection and reads the head of the answer; a
    /// `401` is answered once, on a connection of its own.
    async fn ask(
        &self,
        method: &str,
        write: impl for<'a> Fn(Option<&'a str>) -> Result<Vec<u8>, String>,
    ) -> Result<Answer, String> {
        let mut auth: Option<PasswordClient> = None;
        for attempt in 0..2 {
            let mut conn = self.dial().await?;
            let header = self.authorization(&mut auth, method)?;
            conn.stream.write_all(&write(header.as_deref())?).await.map_err(io_error)?;
            let (head, rest) = read_head(&mut conn).await?;
            let unauthorized = matches!(head.start, Start::Response { status: 401, .. });
            if unauthorized && attempt == 0 && self.target.creds.is_some() {
                auth = Some(challenge(&head)?);
                continue;
            }
            return Ok(Answer { conn, head, rest, auth });
        }
        Err("the server kept asking for authentication".into())
    }

    /// The `Authorization` value for `method` once a challenge has been met.
    fn authorization(&self, auth: &mut Option<PasswordClient>, method: &str) -> Result<Option<String>, String> {
        let (Some(client), Some(creds)) = (auth.as_mut(), self.target.creds.as_ref()) else { return Ok(None) };
        let params = PasswordParams {
            username: &creds.username,
            password: &creds.password,
            uri: &self.target.target,
            method,
            body: Some(&[]),
        };
        client.respond(&params).map(Some).map_err(|_| "the server's authentication cannot be answered".to_owned())
    }

    async fn open_websocket(&self, protocol: &'static str) -> Result<ConnectedStream, String> {
        let key = websocket::key(nonce()?);
        let host = self.target.host_header();
        let answer = self
            .ask("GET", |authorization| {
                websocket::ClientRequest {
                    host: &host,
                    target: &self.target.target,
                    key: &key,
                    protocol,
                    authorization,
                    user_agent: &self.user_agent,
                }
                .write()
                .map_err(|e| e.to_string())
            })
            .await?;
        websocket::check_response(&answer.head, &key).map_err(|e| refusal(&answer.head, &e.to_string()))?;
        let ConnectedStream { stream, local_addr, peer_addr } = answer.conn;
        let piped = pump::websocket(stream, answer.rest, pump::Role::Client);
        Ok(ConnectedStream { stream: Box::new(piped), local_addr, peer_addr })
    }

    fn quicktime<'a>(&'a self, host: &'a str, cookie: &'a str, authorization: Option<&'a str>) -> ClientTunnel<'a> {
        ClientTunnel { host, target: &self.target.target, cookie, authorization, user_agent: &self.user_agent }
    }

    async fn open_http(&self) -> Result<ConnectedStream, String> {
        let cookie = quicktime::cookie(nonce()?);
        let host = self.target.host_header();
        let mut answer = self
            .ask("GET", |auth| self.quicktime(&host, &cookie, auth).request(Half::Get).map_err(|e| e.to_string()))
            .await?;
        quicktime::check_response(&answer.head).map_err(|e| refusal(&answer.head, &e.to_string()))?;
        // The upstream half: its own connection, its own head, and no answer to
        // wait for (the server answers when the tunnel ends).
        let mut up = self.dial().await?;
        let header = self.authorization(&mut answer.auth, "POST")?;
        let request =
            self.quicktime(&host, &cookie, header.as_deref()).request(Half::Post).map_err(|e| e.to_string())?;
        up.stream.write_all(&request).await.map_err(io_error)?;
        let ConnectedStream { stream, local_addr, peer_addr } = answer.conn;
        let piped = pump_http::client(stream, answer.rest, up.stream);
        Ok(ConnectedStream { stream: Box::new(piped), local_addr, peer_addr })
    }
}

impl Connector for TunnelConnector {
    fn connect<'a>(&'a self, _url: &'a Url) -> Pin<Box<dyn Future<Output = io::Result<ConnectedStream>> + Send + 'a>> {
        // The tunnel's own address is the source's, not the RTSP URL retina names.
        // The reason is a sentence for the operator and carries no URL.
        Box::pin(async move { self.open().await.map_err(io::Error::other) })
    }
}

/// 16 bytes from the system's random source.
fn nonce() -> Result<[u8; 16], String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| "no random source for the tunnel".to_owned())?;
    Ok(bytes)
}

fn io_error(error: io::Error) -> String {
    format!("the tunnel's connection failed: {}", error.kind())
}

/// What a refusal says: the server's status and what the tunnel was asking,
/// with a word on a redirect, which is never followed.
fn refusal(head: &Head, said: &str) -> String {
    match head.start {
        Start::Response { status: 300..=399, .. } => format!("{said} (a redirect is not followed)"),
        _ => said.to_owned(),
    }
}

/// Reads the head of the server's answer; what comes after it is returned too.
async fn read_head(conn: &mut ConnectedStream) -> Result<(Head, Vec<u8>), String> {
    let mut seen = Vec::new();
    let mut buf = [0u8; 2048];
    loop {
        match parse_head(&seen, Expect::Response) {
            Ok(Some((head, used))) => return Ok((head, seen.split_off(used))),
            Ok(None) => {}
            Err(error) => return Err(format!("the tunnel's server answered with something that is not HTTP: {error}")),
        }
        match conn.stream.read(&mut buf).await {
            Ok(0) => return Err("the server closed the connection before answering the tunnel".into()),
            Ok(n) => seen.extend_from_slice(buf.get(..n).unwrap_or_default()),
            Err(error) => return Err(io_error(error)),
        }
    }
}

/// The client for the challenges of a `401`: Digest when offered, else Basic.
fn challenge(head: &Head) -> Result<PasswordClient, String> {
    let mut builder = PasswordClient::builder();
    for value in head.all("WWW-Authenticate") {
        builder = builder.challenges(value);
    }
    builder.build().map_err(|_| "the server asks for an authentication this client has not".to_owned())
}

#[cfg(test)]
#[path = "tunnel_tests.rs"]
mod tests;
