//! A bounded WebSocket client (contract C-WS): `ws://` and `wss://`, over this
//! crate's TCP connection ([`crate::connect`]) and TLS ([`crate::Tls`]), with
//! tokio-tungstenite's handshake and framing underneath (already in the graph
//! through the API crate's WebSocket route).
//!
//! What it bounds, because the peer is not trusted: the whole connect, the
//! TLS handshake and the HTTP upgrade share one timeout; the upgrade answer
//! is read up to [`MAX_HANDSHAKE_BYTES`] and no redirect is followed (a 3XX is
//! a refusal, so a stored token never leaves the host it was given for); a
//! message past `max_message` and a frame past it end the connection; a
//! ping is answered by the framing layer and a pong is swallowed. Nothing
//! here puts a URL, a header value or a token into an error.

use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::error::ProtocolError;
use tokio_tungstenite::tungstenite::http::{HeaderName, HeaderValue};
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::{Error as WsProtocolError, Message};
use tokio_tungstenite::{WebSocketStream, client_async_with_config};

use crate::tls::{Tls, TlsStream};

/// The most bytes of the HTTP upgrade answer read before it is refused.
pub const MAX_HANDSHAKE_BYTES: usize = 64 * 1024;
/// The most headers a caller may add to the upgrade request.
pub const MAX_EXTRA_HEADERS: usize = 16;
/// The longest URL taken (bytes).
pub const MAX_URL_BYTES: usize = 4096;

/// Why a WebSocket could not be opened or ended.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WsError {
    /// The URL is not a `ws://` or `wss://` URL this client takes.
    #[error("websocket URL: {0}")]
    Url(String),
    /// No TCP connection: the sentence says why (never the URL).
    #[error("connect: {0}")]
    Connect(String),
    /// The TLS handshake failed: the sentence says why.
    #[error("{0}")]
    Tls(String),
    /// The server answered the upgrade with this HTTP status (a refusal or a redirect).
    #[error("the upgrade was answered with HTTP {0}")]
    Status(u16),
    /// The upgrade did not complete: bad answer, too long, wrong accept key.
    #[error("websocket handshake: {0}")]
    Handshake(String),
    /// The connect, the TLS handshake and the upgrade took longer than allowed.
    #[error("the websocket connection took over {0} s")]
    Timeout(u64),
    /// A message or frame past the cap.
    #[error("a websocket message exceeded {0} bytes")]
    TooLarge(usize),
    /// The peer broke the framing or sent text that is not UTF-8.
    #[error("websocket protocol: {0}")]
    Protocol(String),
    /// The transport failed after the upgrade.
    #[error("websocket io: {0}")]
    Io(String),
}

/// A parsed `ws://` or `wss://` URL: scheme, host, port and request target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WsUrl {
    /// `wss://` (TLS) rather than `ws://`.
    pub tls: bool,
    /// The host or address, without brackets.
    pub host: String,
    /// The port (80 or 443 when the URL has none).
    pub port: u16,
    /// Path and query, starting with `/`.
    pub target: String,
}

impl WsUrl {
    /// Parses `url`. Refused: another scheme, an empty host, user information,
    /// a bad port, a control character, a URL over [`MAX_URL_BYTES`].
    pub fn parse(url: &str) -> Result<Self, WsError> {
        let bad = |why: &str| WsError::Url(why.to_owned());
        if url.len() > MAX_URL_BYTES {
            return Err(bad("too long"));
        }
        if url.bytes().any(|b| b <= b' ' || b == 0x7f) {
            return Err(bad("contains a space or control character"));
        }
        let (tls, rest) = if let Some(rest) = strip_scheme(url, "wss://") {
            (true, rest)
        } else if let Some(rest) = strip_scheme(url, "ws://") {
            (false, rest)
        } else {
            return Err(bad("the scheme must be ws:// or wss://"));
        };
        let (authority, target) = match rest.find(['/', '?']) {
            Some(i) => {
                let (a, t) = rest.split_at(i);
                (a, if t.starts_with('/') { t.to_owned() } else { format!("/{t}") })
            }
            None => (rest, "/".to_owned()),
        };
        if authority.contains('@') {
            return Err(bad("user information is not accepted"));
        }
        let default = if tls { 443 } else { 80 };
        let (host, port) = split_authority(authority, default).ok_or_else(|| bad("the host or port is invalid"))?;
        Ok(Self { tls, host, port, target: target.split('#').next().unwrap_or("/").to_owned() })
    }

    /// The `host[:port]` of the `Host` header.
    fn host_header(&self) -> String {
        let host = if self.host.contains(':') { format!("[{}]", self.host) } else { self.host.clone() };
        let default = if self.tls { 443 } else { 80 };
        if self.port == default { host } else { format!("{host}:{}", self.port) }
    }
}

fn strip_scheme<'a>(url: &'a str, scheme: &str) -> Option<&'a str> {
    let head = url.get(..scheme.len())?;
    head.eq_ignore_ascii_case(scheme).then(|| &url[scheme.len()..])
}

fn split_authority(authority: &str, default: u16) -> Option<(String, u16)> {
    if let Some(inner) = authority.strip_prefix('[') {
        let (host, tail) = inner.split_once(']')?;
        let port = match tail {
            "" => default,
            _ => tail.strip_prefix(':')?.parse().ok()?,
        };
        return (!host.is_empty()).then(|| (host.to_owned(), port));
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h, p.parse().ok()?),
        None => (authority, default),
    };
    (!host.is_empty() && !host.contains(':') && port != 0).then(|| (host.to_owned(), port))
}

/// How a connection is opened and bounded.
#[derive(Debug, Clone)]
pub struct WsOptions {
    /// The one budget of the TCP connect, the TLS handshake and the upgrade.
    pub connect_timeout: Duration,
    /// The largest message (and frame) taken, in bytes.
    pub max_message: usize,
    /// Whether a `wss://` certificate is checked.
    pub verify: bool,
    /// Headers added to the upgrade request (`Authorization`, `Origin`).
    pub headers: Vec<(String, String)>,
}

impl Default for WsOptions {
    fn default() -> Self {
        Self { connect_timeout: Duration::from_secs(10), max_message: 16 << 20, verify: true, headers: Vec::new() }
    }
}

/// One message read from the peer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WsMessage {
    /// A text message.
    Text(String),
    /// A binary message.
    Binary(Vec<u8>),
}

/// The socket under the framing: TCP or TLS over it.
enum Transport {
    Plain(TcpStream),
    Secure(Box<TlsStream<TcpStream>>),
}

/// The transport with a read budget that holds until the upgrade is done.
struct Guarded {
    inner: Transport,
    budget: usize,
}

impl AsyncRead for Guarded {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        let this = &mut *self;
        let before = buf.filled().len();
        let result = match &mut this.inner {
            Transport::Plain(s) => Pin::new(s).poll_read(cx, buf),
            Transport::Secure(s) => Pin::new(s.as_mut()).poll_read(cx, buf),
        };
        if let Poll::Ready(Ok(())) = result {
            let got = buf.filled().len().saturating_sub(before);
            if got > this.budget {
                return Poll::Ready(Err(std::io::Error::other("the upgrade answer is too long")));
            }
            this.budget = this.budget.saturating_sub(got);
        }
        result
    }
}

impl AsyncWrite for Guarded {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        match &mut self.inner {
            Transport::Plain(s) => Pin::new(s).poll_write(cx, buf),
            Transport::Secure(s) => Pin::new(s.as_mut()).poll_write(cx, buf),
        }
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match &mut self.inner {
            Transport::Plain(s) => Pin::new(s).poll_flush(cx),
            Transport::Secure(s) => Pin::new(s.as_mut()).poll_flush(cx),
        }
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match &mut self.inner {
            Transport::Plain(s) => Pin::new(s).poll_shutdown(cx),
            Transport::Secure(s) => Pin::new(s.as_mut()).poll_shutdown(cx),
        }
    }
}

/// An open WebSocket.
pub struct WebSocket {
    inner: WebSocketStream<Guarded>,
    max_message: usize,
    close_code: Option<u16>,
}

impl std::fmt::Debug for WebSocket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WebSocket").field("max_message", &self.max_message).finish_non_exhaustive()
    }
}

/// Opens `url` as [`WsUrl::parse`] reads it, within `options.connect_timeout`
/// in all (connect, TLS and upgrade). `tls` is the trust of a `wss://` URL.
pub async fn connect(url: &str, options: &WsOptions, tls: &Tls) -> Result<WebSocket, WsError> {
    open(url, options, tls, None).await
}

/// [`connect`] for a `wss://` URL whose one allowed certificate has the
/// SHA-256 digest `pin` (`#fingerprint=`): no root is read and no name is
/// checked ([`Tls::handshake_pinned`]). `options.verify` plays no part.
pub async fn connect_pinned(url: &str, options: &WsOptions, pin: [u8; 32], tls: &Tls) -> Result<WebSocket, WsError> {
    open(url, options, tls, Some(pin)).await
}

async fn open(url: &str, options: &WsOptions, tls: &Tls, pin: Option<[u8; 32]>) -> Result<WebSocket, WsError> {
    let parsed = WsUrl::parse(url)?;
    let request = build_request(&parsed, options)?;
    let budget = options.connect_timeout;
    let started = tokio::time::Instant::now();
    let work = async {
        let tcp = crate::connect::connect(&parsed.host, parsed.port, budget).await.map_err(WsError::Connect)?;
        let transport = if parsed.tls {
            let left = budget.saturating_sub(started.elapsed());
            let secured = match pin {
                Some(pin) => tls.handshake_pinned(&parsed.host, pin, tcp, left).await,
                None => tls.handshake(&parsed.host, options.verify, tcp, left).await,
            }
            .map_err(WsError::Tls)?;
            Transport::Secure(Box::new(secured))
        } else {
            Transport::Plain(tcp)
        };
        let stream = Guarded { inner: transport, budget: MAX_HANDSHAKE_BYTES };
        let config = WebSocketConfig::default()
            .max_message_size(Some(options.max_message))
            .max_frame_size(Some(options.max_message));
        let (mut socket, _) = client_async_with_config(request, stream, Some(config)).await.map_err(handshake_error)?;
        socket.get_mut().budget = usize::MAX;
        Ok(WebSocket { inner: socket, max_message: options.max_message, close_code: None })
    };
    match tokio::time::timeout(budget, work).await {
        Ok(result) => result,
        Err(_) => Err(WsError::Timeout(budget.as_secs().max(1))),
    }
}

fn build_request(
    url: &WsUrl,
    options: &WsOptions,
) -> Result<tokio_tungstenite::tungstenite::handshake::client::Request, WsError> {
    if options.headers.len() > MAX_EXTRA_HEADERS {
        return Err(WsError::Url("too many request headers".to_owned()));
    }
    let scheme = if url.tls { "wss" } else { "ws" };
    // The host is the one tungstenite puts in the Host header: bracket a literal v6 address.
    let uri = format!("{scheme}://{}{}", url.host_header(), url.target);
    let mut request = uri.into_client_request().map_err(|e| WsError::Url(e.to_string()))?;
    for (name, value) in &options.headers {
        let name =
            HeaderName::from_bytes(name.as_bytes()).map_err(|_| WsError::Url("a header name is invalid".into()))?;
        let mut value = HeaderValue::from_str(value).map_err(|_| WsError::Url("a header value is invalid".into()))?;
        value.set_sensitive(true);
        request.headers_mut().insert(name, value);
    }
    Ok(request)
}

fn handshake_error(error: WsProtocolError) -> WsError {
    match error {
        WsProtocolError::Http(response) => WsError::Status(response.status().as_u16()),
        WsProtocolError::Io(e) => WsError::Handshake(e.to_string()),
        other => WsError::Handshake(other.to_string()),
    }
}

fn read_error(error: WsProtocolError, max: usize) -> WsError {
    match error {
        WsProtocolError::Capacity(_) => WsError::TooLarge(max),
        // The peer's connection went away with no close frame: a transport failure, not a breach of the framing.
        WsProtocolError::Protocol(ProtocolError::ResetWithoutClosingHandshake) => WsError::Io(error.to_string()),
        WsProtocolError::Utf8(_) | WsProtocolError::Protocol(_) | WsProtocolError::Http(_) => {
            WsError::Protocol(error.to_string())
        }
        other => WsError::Io(other.to_string()),
    }
}

impl WebSocket {
    /// Sends a text message.
    pub async fn send_text(&mut self, text: String) -> Result<(), WsError> {
        self.send(Message::text(text)).await
    }

    /// Sends a binary message.
    pub async fn send_binary(&mut self, data: Vec<u8>) -> Result<(), WsError> {
        self.send(Message::binary(data)).await
    }

    async fn send(&mut self, message: Message) -> Result<(), WsError> {
        self.inner.send(message).await.map_err(|e| read_error(e, self.max_message))
    }

    /// The next text or binary message; `Ok(None)` when the peer closed in order.
    /// Cancel-safe: dropping the future between messages loses nothing.
    pub async fn recv(&mut self) -> Result<Option<WsMessage>, WsError> {
        loop {
            match self.inner.next().await {
                None => return Ok(None),
                Some(Err(WsProtocolError::ConnectionClosed | WsProtocolError::AlreadyClosed)) => return Ok(None),
                Some(Err(e)) => return Err(read_error(e, self.max_message)),
                Some(Ok(Message::Text(t))) => return Ok(Some(WsMessage::Text(t.as_str().to_owned()))),
                Some(Ok(Message::Binary(b))) => return Ok(Some(WsMessage::Binary(b.to_vec()))),
                Some(Ok(Message::Close(frame))) => {
                    self.close_code = frame.map(|f| u16::from(f.code));
                    return Ok(None);
                }
                // A ping is answered by the framing layer on the next flush; a pong is noise.
                Some(Ok(_)) => {}
            }
        }
    }

    /// The status code of the close frame the peer sent, once [`recv`](Self::recv)
    /// has answered `Ok(None)` because of one (1001 going away, 1012 service
    /// restart...); `None` when it closed without a code or has not closed.
    pub fn close_code(&self) -> Option<u16> {
        self.close_code
    }

    /// Closes in order (a close frame, then the transport), within `grace`.
    pub async fn close(&mut self, grace: Duration) {
        let _ = tokio::time::timeout(grace, self.inner.close(None)).await;
    }
}

#[cfg(test)]
#[path = "ws_tests.rs"]
mod tests;
