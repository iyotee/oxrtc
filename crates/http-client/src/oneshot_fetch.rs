//! Reading an answer: the excerpt of [`HttpCaller::call`] and the whole body of
//! [`HttpCaller::fetch`] (an authentication backend's verdict, a key set).

use http::header::{ETAG, LOCATION, RETRY_AFTER};
use http::{HeaderName, Method};
use http_body_util::BodyExt;
use hyper::body::Incoming;

use super::{Call, CallError, HttpCaller, header, io_error, key_of};

/// A whole answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fetched {
    /// The status code.
    pub status: u16,
    /// The `ETag` header.
    pub etag: Option<String>,
    /// The `Location` header of a redirect, which is never followed here.
    pub location: Option<String>,
    /// The body, at most the limit asked for.
    pub body: Vec<u8>,
    /// The body was longer than the limit: what is above is its beginning, and
    /// the connection was closed.
    pub too_long: bool,
}

/// How much of a body is kept and read.
#[derive(Debug, Clone, Copy)]
pub(super) struct Limits {
    pub(super) keep: usize,
    pub(super) max: usize,
}

/// What [`read_answer`] found.
pub(super) struct Answered {
    pub(super) status: u16,
    pub(super) retry_after: Option<String>,
    pub(super) etag: Option<String>,
    pub(super) location: Option<String>,
    pub(super) body: Vec<u8>,
    pub(super) read: usize,
    pub(super) cut: bool,
}

impl HttpCaller {
    /// Sends `call` like [`HttpCaller::call`] and returns the body, up to
    /// `limit` bytes.
    ///
    /// # Errors
    /// See [`CallError`]. A status of 4xx or 5xx is an answer, not an error.
    pub async fn fetch(&self, call: &Call, limit: usize) -> Result<Fetched, CallError> {
        let key = key_of(&call.url)?;
        let method = Method::from_bytes(call.method.as_bytes()).map_err(|_| CallError::Invalid("a method"))?;
        if ![Method::POST, Method::GET].contains(&method) {
            return Err(CallError::Invalid("a method"));
        }
        let mut headers = Vec::with_capacity(call.headers.len());
        for (name, value) in &call.headers {
            headers.push(header(name, value)?);
        }
        // One byte past the limit is read, to tell a body of exactly the limit
        // from a longer one.
        let limits = Limits { keep: limit, max: limit.saturating_add(1) };
        let answer = tokio::time::timeout(call.deadline, self.exchange(call, &key, &method, &headers, limits))
            .await
            .map_err(|_| CallError::Timeout)??;
        Ok(Fetched {
            status: answer.status,
            etag: answer.etag,
            location: answer.location,
            too_long: answer.read > limit,
            body: answer.body,
        })
    }
}

/// Reads the head and the body within `limits`. The flag is whether the whole
/// body was read (so the connection may be kept).
pub(super) async fn read_answer(
    response: http::Response<Incoming>,
    limits: Limits,
) -> Result<(Answered, bool), CallError> {
    let status = response.status().as_u16();
    let text = |name: HeaderName| response.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_owned);
    let (retry_after, etag, location) = (text(RETRY_AFTER), text(ETAG), text(LOCATION));
    let mut body = response.into_body();
    let mut kept = Vec::new();
    let mut read = 0usize;
    let mut cut = false;
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|e| io_error(&e))?;
        let Some(data) = frame.data_ref() else { continue };
        let room = limits.max - read;
        let take = data.len().min(room);
        let head_room = limits.keep.saturating_sub(kept.len());
        kept.extend_from_slice(data.get(..take.min(head_room)).unwrap_or_default());
        read += take;
        if take < data.len() || read >= limits.max {
            cut = true;
            break;
        }
    }
    Ok((Answered { status, retry_after, etag, location, body: kept, read, cut }, !cut))
}
