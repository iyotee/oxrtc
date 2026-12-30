//! The network of the authentication methods (F20): `oxrtc_auth`'s
//! [`HttpTransport`] over `oxrtc-http-client`'s bounded [`HttpCaller`].
//!
//! One caller per certificate pin (the trust is a property of a caller, and
//! there are as many pins as the file names: a backend's and a key set's).
//! Connections are kept and reused, so a backend asked per request costs no
//! handshake after the first (MediaMTX 1.21.3 opens and closes one per call).
//! A `POST` follows no redirect; a `GET` follows at most three, within the
//! origin or from `http` to `https` on the same host.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use bytes::Bytes;
use futures_util::future::BoxFuture;
use oxrtc_auth::transport::{HttpGet, HttpPost, HttpReply, HttpTransport, Pin, TransportError};
use oxrtc_http_client::{Call, CallError, CallTls, CallerConfig, Fetched, HttpCaller};
use tokio::time::Instant;
use url::Url;

/// The redirects a `GET` follows.
const MAX_REDIRECTS: usize = 3;

/// The authentication methods' HTTP.
#[derive(Default)]
pub struct CallerTransport {
    /// Certificates (DER) trusted besides the system's.
    extra_roots: Vec<Vec<u8>>,
    callers: Mutex<HashMap<Option<[u8; 32]>, Arc<HttpCaller>>>,
}

impl CallerTransport {
    /// A transport that trusts the system's authorities.
    pub fn new() -> Self {
        Self::default()
    }

    /// The same, trusting these certificates too.
    pub fn with_roots(extra_roots: Vec<Vec<u8>>) -> Self {
        Self { extra_roots, callers: Mutex::default() }
    }

    fn caller(&self, pin: Option<Pin>) -> Arc<HttpCaller> {
        let key = pin.map(|pin| pin.0);
        let mut callers = self.callers.lock().unwrap_or_else(PoisonError::into_inner);
        let caller = callers.entry(key).or_insert_with(|| {
            Arc::new(HttpCaller::new(CallerConfig {
                extra_roots: self.extra_roots.clone(),
                tls: key.map_or(CallTls::Verify, CallTls::Pinned),
                // every call has its own deadline, which covers the connection
                connect_timeout: Duration::from_secs(60),
                ..CallerConfig::default()
            }))
        });
        Arc::clone(caller)
    }
}

fn parse(url: &str) -> Result<Url, TransportError> {
    let url = Url::parse(url).map_err(|_| TransportError::BadUrl)?;
    let http = matches!(url.scheme(), "http" | "https");
    if http && url.host().is_some() && url.username().is_empty() && url.password().is_none() {
        Ok(url)
    } else {
        Err(TransportError::BadUrl)
    }
}

fn failed(error: &CallError) -> TransportError {
    match error {
        CallError::Invalid(_) => TransportError::BadUrl,
        CallError::Connect => TransportError::Connect,
        CallError::Tls(_) => TransportError::Tls,
        CallError::Timeout => TransportError::Timeout,
        CallError::Reset | CallError::Protocol => TransportError::Protocol,
    }
}

/// A body past the limit is an error only when it would have been read.
fn reply(fetched: Fetched) -> Result<HttpReply, TransportError> {
    if fetched.too_long && (200..300).contains(&fetched.status) {
        return Err(TransportError::TooLarge);
    }
    Ok(HttpReply { status: fetched.status, etag: fetched.etag, body: fetched.body })
}

/// Where a redirect may lead: the same origin, or `https` of the same host from
/// `http`.
fn follows(from: &Url, location: &str) -> Result<Url, TransportError> {
    let to = from.join(location).map_err(|_| TransportError::Redirect)?;
    let same = from.origin() == to.origin();
    let upgraded = from.scheme() == "http" && to.scheme() == "https" && from.host() == to.host();
    if (same || upgraded) && to.username().is_empty() && to.password().is_none() {
        Ok(to)
    } else {
        Err(TransportError::Redirect)
    }
}

impl HttpTransport for CallerTransport {
    fn get<'a>(&'a self, request: &'a HttpGet) -> BoxFuture<'a, Result<HttpReply, TransportError>> {
        Box::pin(async move {
            let caller = self.caller(request.pin);
            let mut url = parse(&request.url)?;
            let headers: Vec<(String, String)> =
                request.if_none_match.iter().map(|tag| ("If-None-Match".to_owned(), tag.clone())).collect();
            let deadline = Instant::now() + request.timeout;
            for _ in 0..=MAX_REDIRECTS {
                let call = Call {
                    method: "GET".to_owned(),
                    url: url.clone(),
                    headers: headers.clone(),
                    body: Bytes::new(),
                    deadline: deadline.saturating_duration_since(Instant::now()),
                };
                let fetched = caller.fetch(&call, request.max_body).await.map_err(|error| failed(&error))?;
                match (&fetched.location, fetched.status) {
                    (Some(location), 301 | 302 | 303 | 307 | 308) => url = follows(&url, location)?,
                    _ => return reply(fetched),
                }
            }
            Err(TransportError::Redirect)
        })
    }

    fn post_json<'a>(&'a self, request: &'a HttpPost) -> BoxFuture<'a, Result<HttpReply, TransportError>> {
        Box::pin(async move {
            let mut headers = vec![("Content-Type".to_owned(), "application/json".to_owned())];
            headers.extend(request.headers.iter().cloned());
            let call = Call {
                method: "POST".to_owned(),
                url: parse(&request.url)?,
                headers,
                body: Bytes::from(request.body.clone()),
                deadline: request.timeout,
            };
            let fetched = self.caller(request.pin).fetch(&call, request.max_body).await;
            reply(fetched.map_err(|error| failed(&error))?)
        })
    }
}

#[cfg(test)]
#[path = "auth_transport_tests.rs"]
mod tests;
