//! One request, one answer: the caller of web hooks (F23).
//!
//! [`HttpCaller`] sends a request with a body to an `http` or `https` URL and
//! reads the answer's status, its `Retry-After` and the first
//! [`EXCERPT_BYTES`] of its body. It is not a camera client: no redirect is
//! followed (a `3xx` is an answer like any other: the caller decides), no
//! credential is answered, and nothing it reports ever quotes the URL, which
//! is a secret (Slack, Discord and ntfy carry a token in the path).
//!
//! Connections are kept: up to [`KEEP_PER_ORIGIN`] idle ones per origin, for
//! [`IDLE_KEEP`]. An answer longer than [`MAX_ANSWER_BYTES`] is not read to
//! its end: it is cut and its connection closed, so a hostile sink cannot make
//! the caller read for ever or hold a pool slot.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use bytes::Bytes;
use http::header::{CONNECTION, CONTENT_LENGTH, HOST, RETRY_AFTER, USER_AGENT};
use http::{HeaderName, HeaderValue, Method, Version};
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::client::conn::http1::{self, SendRequest};
use hyper_util::rt::TokioIo;
use oxrtc_net::Tls;
use thiserror::Error;
use tokio::task::JoinHandle;
use url::Url;

use crate::eof::CloseIsEof;
use crate::fetch::MAX_HEAD_BYTES;

/// The most of an answer's body that is read; the rest is not.
pub const MAX_ANSWER_BYTES: usize = 64 * 1024;
/// The part of the body kept for the delivery log.
pub const EXCERPT_BYTES: usize = 1024;
/// Idle connections kept for one origin.
pub const KEEP_PER_ORIGIN: usize = 4;
/// How long an idle connection is kept.
pub const IDLE_KEEP: Duration = Duration::from_secs(30);

/// How the server's certificate is judged, for an `https` URL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallTls {
    /// The system's roots, and the caller's own authority.
    Verify,
    /// No check at all (the operator wrote `insecure: true`).
    Insecure,
    /// The one certificate whose SHA-256 digest this is, whoever signed it.
    Pinned([u8; 32]),
}

/// What an [`HttpCaller`] is.
#[derive(Debug, Clone)]
pub struct CallerConfig {
    /// `User-Agent` of every request.
    pub user_agent: String,
    /// Certificates (DER) an `https` sink's may chain to, besides the system's.
    pub extra_roots: Vec<Vec<u8>>,
    /// How a certificate is judged.
    pub tls: CallTls,
    /// A connection, with its TLS handshake, may take this long.
    pub connect_timeout: Duration,
}

impl Default for CallerConfig {
    fn default() -> Self {
        Self {
            user_agent: concat!("oxrtc/", env!("CARGO_PKG_VERSION")).to_owned(),
            extra_roots: Vec::new(),
            tls: CallTls::Verify,
            connect_timeout: Duration::from_secs(2),
        }
    }
}

/// A request.
#[derive(Debug, Clone)]
pub struct Call {
    /// `POST`, `PUT`, `PATCH` or `GET`.
    pub method: String,
    /// Where to. Never printed.
    pub url: Url,
    /// Headers besides `Host`, `User-Agent` and `Content-Length`.
    pub headers: Vec<(String, String)>,
    /// The body (empty for none).
    pub body: Bytes,
    /// The whole call (connect, send, head and body) is cut at this.
    pub deadline: Duration,
}

/// An answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallReply {
    /// The status code.
    pub status: u16,
    /// `Retry-After`, as written.
    pub retry_after: Option<String>,
    /// The first bytes of the body.
    pub excerpt: Vec<u8>,
    /// Bytes of the body that were read.
    pub read: usize,
    /// The body was longer than [`MAX_ANSWER_BYTES`] and was cut.
    pub cut: bool,
}

/// Why a call has no answer. The texts never hold the URL or a header.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CallError {
    /// The request itself is not one (a scheme, a header, a method).
    #[error("the request is not valid: {0}")]
    Invalid(&'static str),
    /// No connection could be made (the name, the route, the port).
    #[error("could not connect")]
    Connect,
    /// The TLS handshake failed: the sentence says why, without the host.
    #[error("{0}")]
    Tls(String),
    /// The deadline passed.
    #[error("timed out")]
    Timeout,
    /// The connection ended or was reset before the answer was complete.
    #[error("the connection ended before the answer")]
    Reset,
    /// The answer is not HTTP.
    #[error("the answer is not valid HTTP")]
    Protocol,
}

/// Counters, for tests and the stats of the engine.
#[derive(Debug, Default)]
pub struct CallerStats {
    /// Connections opened.
    pub connects: AtomicU64,
    /// Calls that reused a kept connection.
    pub reuses: AtomicU64,
    /// Requests sent.
    pub requests: AtomicU64,
}

type Key = (bool, String, u16);

struct Conn {
    sender: SendRequest<Full<Bytes>>,
    task: JoinHandle<()>,
    since: Instant,
}

impl Drop for Conn {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Sends requests and reads their answers, keeping connections.
pub struct HttpCaller {
    cfg: CallerConfig,
    tls: Tls,
    idle: Mutex<HashMap<Key, Vec<Conn>>>,
    stats: CallerStats,
}

impl std::fmt::Debug for HttpCaller {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpCaller").field("tls", &self.cfg.tls).finish_non_exhaustive()
    }
}

fn key_of(url: &Url) -> Result<Key, CallError> {
    let tls = match url.scheme() {
        "http" => false,
        "https" => true,
        _ => return Err(CallError::Invalid("only http and https")),
    };
    if !url.username().is_empty() || url.password().is_some() {
        return Err(CallError::Invalid("no credentials in the URL"));
    }
    let host = match url.host() {
        Some(url::Host::Domain(name)) => name.to_owned(),
        Some(url::Host::Ipv4(ip)) => ip.to_string(),
        Some(url::Host::Ipv6(ip)) => ip.to_string(),
        None => return Err(CallError::Invalid("no host")),
    };
    let port = url.port_or_known_default().unwrap_or(if tls { 443 } else { 80 });
    Ok((tls, host, port))
}

/// Sets `name: value` unless it is a header the caller sets itself.
fn header(name: &str, value: &str) -> Result<(HeaderName, HeaderValue), CallError> {
    let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| CallError::Invalid("a header name"))?;
    if [HOST, CONTENT_LENGTH, CONNECTION, USER_AGENT, http::header::TRANSFER_ENCODING].contains(&name) {
        return Err(CallError::Invalid("a header the caller sets itself"));
    }
    let mut value = HeaderValue::from_str(value).map_err(|_| CallError::Invalid("a header value"))?;
    value.set_sensitive(true);
    Ok((name, value))
}

fn io_error(error: &hyper::Error) -> CallError {
    if error.is_parse() || error.is_parse_status() { CallError::Protocol } else { CallError::Reset }
}

impl HttpCaller {
    /// A caller with its own pool.
    #[must_use]
    pub fn new(cfg: CallerConfig) -> Self {
        let tls = Tls::new(cfg.extra_roots.clone());
        Self { cfg, tls, idle: Mutex::new(HashMap::new()), stats: CallerStats::default() }
    }

    /// The counters.
    #[must_use]
    pub fn stats(&self) -> &CallerStats {
        &self.stats
    }

    /// Idle connections kept now, all origins.
    #[must_use]
    pub fn idle_connections(&self) -> usize {
        self.idle.lock().map_or(0, |map| map.values().map(Vec::len).sum())
    }

    /// Sends `call` and reads the answer, within `call.deadline` in all.
    ///
    /// # Errors
    /// See [`CallError`]. A status of 4xx or 5xx is an answer, not an error.
    pub async fn call(&self, call: &Call) -> Result<CallReply, CallError> {
        let key = key_of(&call.url)?;
        let method = Method::from_bytes(call.method.as_bytes()).map_err(|_| CallError::Invalid("a method"))?;
        if ![Method::POST, Method::PUT, Method::PATCH, Method::GET].contains(&method) {
            return Err(CallError::Invalid("a method"));
        }
        let mut headers = Vec::with_capacity(call.headers.len());
        for (name, value) in &call.headers {
            headers.push(header(name, value)?);
        }
        tokio::time::timeout(call.deadline, self.exchange(call, &key, &method, &headers))
            .await
            .map_err(|_| CallError::Timeout)?
    }

    async fn exchange(
        &self,
        call: &Call,
        key: &Key,
        method: &Method,
        headers: &[(HeaderName, HeaderValue)],
    ) -> Result<CallReply, CallError> {
        let mut stale_retried = false;
        loop {
            let (mut conn, reused) = match self.take(key) {
                Some(conn) => (conn, true),
                None => (self.connect(key).await?, false),
            };
            let request = self.build(call, method, headers)?;
            self.stats.requests.fetch_add(1, Ordering::Relaxed);
            let sent = async {
                conn.sender.ready().await?;
                conn.sender.send_request(request).await
            }
            .await;
            let response = match sent {
                Ok(response) => response,
                Err(_) if reused && !stale_retried => {
                    stale_retried = true;
                    continue;
                }
                Err(error) => return Err(io_error(&error)),
            };
            if reused {
                self.stats.reuses.fetch_add(1, Ordering::Relaxed);
            }
            let keep = response.version() != Version::HTTP_10
                && !response.headers().get(CONNECTION).is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"close"));
            let (reply, complete) = read_answer(response).await?;
            if keep && complete {
                self.put(key, conn);
            }
            return Ok(reply);
        }
    }

    fn take(&self, key: &Key) -> Option<Conn> {
        let mut map = self.idle.lock().ok()?;
        let list = map.get_mut(key)?;
        while let Some(conn) = list.pop() {
            if !conn.sender.is_closed() && conn.since.elapsed() < IDLE_KEEP {
                return Some(conn);
            }
        }
        None
    }

    fn put(&self, key: &Key, mut conn: Conn) {
        if conn.sender.is_closed() {
            return;
        }
        conn.since = Instant::now();
        if let Ok(mut map) = self.idle.lock() {
            let list = map.entry(key.clone()).or_default();
            list.retain(|c| !c.sender.is_closed() && c.since.elapsed() < IDLE_KEEP);
            if list.len() < KEEP_PER_ORIGIN {
                list.push(conn);
            }
        }
    }

    async fn connect(&self, key: &Key) -> Result<Conn, CallError> {
        let (tls, host, port) = key;
        let budget = self.cfg.connect_timeout;
        let started = Instant::now();
        let tcp = oxrtc_net::connect(host, *port, budget).await.map_err(|_| CallError::Connect)?;
        let _ = tcp.set_nodelay(true);
        self.stats.connects.fetch_add(1, Ordering::Relaxed);
        if !*tls {
            return Self::handshake(tcp).await;
        }
        let left = budget.saturating_sub(started.elapsed()).max(Duration::from_millis(100));
        let secured = match self.cfg.tls {
            CallTls::Pinned(pin) => self.tls.handshake_pinned(host, pin, tcp, left).await,
            CallTls::Verify => self.tls.handshake(host, true, tcp, left).await,
            CallTls::Insecure => self.tls.handshake(host, false, tcp, left).await,
        }
        .map_err(CallError::Tls)?;
        Self::handshake(CloseIsEof(secured)).await
    }

    async fn handshake<I>(io: I) -> Result<Conn, CallError>
    where
        I: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    {
        let (sender, connection) = http1::Builder::new()
            .max_buf_size(MAX_HEAD_BYTES)
            .handshake(TokioIo::new(io))
            .await
            .map_err(|_| CallError::Protocol)?;
        let task = tokio::spawn(async move {
            let _ = connection.await;
        });
        Ok(Conn { sender, task, since: Instant::now() })
    }

    fn build(
        &self,
        call: &Call,
        method: &Method,
        headers: &[(HeaderName, HeaderValue)],
    ) -> Result<http::Request<Full<Bytes>>, CallError> {
        let url = &call.url;
        let target = &url[url::Position::BeforePath..url::Position::AfterQuery];
        let host = match url.port() {
            Some(port) => format!("{}:{port}", url.host_str().unwrap_or_default()),
            None => url.host_str().unwrap_or_default().to_owned(),
        };
        let mut built = http::Request::builder()
            .method(method.clone())
            .uri(if target.is_empty() { "/" } else { target })
            .header(HOST, host)
            .header(
                USER_AGENT,
                HeaderValue::from_str(&self.cfg.user_agent).map_err(|_| CallError::Invalid("the user agent"))?,
            );
        let map = built.headers_mut().ok_or(CallError::Invalid("the request"))?;
        for (name, value) in headers {
            map.append(name.clone(), value.clone());
        }
        let body = if *method == Method::GET { Bytes::new() } else { call.body.clone() };
        built.body(Full::new(body)).map_err(|_| CallError::Invalid("the request"))
    }
}

/// Reads the head and the start of the body. `complete` is whether the whole
/// body was read (so the connection may be kept).
async fn read_answer(response: http::Response<Incoming>) -> Result<(CallReply, bool), CallError> {
    let status = response.status().as_u16();
    let retry_after = response.headers().get(RETRY_AFTER).and_then(|v| v.to_str().ok()).map(str::to_owned);
    let mut body = response.into_body();
    let mut excerpt = Vec::new();
    let mut read = 0usize;
    let mut cut = false;
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|e| io_error(&e))?;
        let Some(data) = frame.data_ref() else { continue };
        let room = MAX_ANSWER_BYTES - read;
        let take = data.len().min(room);
        let head_room = EXCERPT_BYTES.saturating_sub(excerpt.len());
        excerpt.extend_from_slice(data.get(..take.min(head_room)).unwrap_or_default());
        read += take;
        if take < data.len() || read >= MAX_ANSWER_BYTES {
            cut = true;
            break;
        }
    }
    Ok((CallReply { status, retry_after, excerpt, read, cut }, !cut))
}

#[cfg(test)]
#[path = "oneshot_tests.rs"]
mod tests;
