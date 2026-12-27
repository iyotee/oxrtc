//! The recordings over HTTP (F19): `/api/recordings/list` and `get`, and the
//! same two as MediaMTX 1.21.3's `/list` and `/get` on `playback.listen`
//! (`crate::playback_server`). go2rtc 1.9.15 records nothing.
//!
//! What a request asks is read by `oxrtc-playback` as MediaMTX reads it, and
//! answered by its [`Catalog`]; here are the routes, the bounds and the
//! bodies, MediaMTX's on both listeners, errors included.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::ConnectInfo;
use axum::http::{Extensions, HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use oxrtc_playback::answer::error_json;
use oxrtc_playback::query::{self, NO_SEGMENTS, Params};
use oxrtc_playback::{Catalog, CatalogError, NoRecordings};

use crate::ApiState;
use crate::counted::PeerAddr;
use crate::slots::Slots;

mod get;
mod list;
mod streams;

pub(crate) use get::get;
pub(crate) use list::{list, write};
pub(crate) use streams::{segments, streams};

/// `Content-Type` of every JSON answer of these routes, MediaMTX's.
const JSON: &str = "application/json; charset=utf-8";

/// The bounds of the recording routes (`playback:`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlaybackLimits {
    /// Recordings being sent at once, every client together.
    pub max_responses: usize,
    /// Of them, to one address.
    pub max_responses_per_ip: usize,
    /// Most entries of one `list`.
    pub max_entries: usize,
    /// The longest `get`: a longer `duration` is this one.
    pub max_duration: Duration,
}

impl Default for PlaybackLimits {
    fn default() -> Self {
        Self {
            max_responses: 32,
            max_responses_per_ip: 8,
            max_entries: 10_000,
            max_duration: Duration::from_secs(86_400),
        }
    }
}

/// What the recording routes share.
pub(crate) struct Recordings {
    pub(crate) catalog: Arc<dyn Catalog>,
    pub(crate) limits: PlaybackLimits,
    /// The responses of `get` open, on both listeners.
    pub(crate) slots: Slots,
}

impl Recordings {
    pub(crate) fn new(catalog: Arc<dyn Catalog>, limits: PlaybackLimits) -> Self {
        let slots = Slots::new("recording response", limits.max_responses, limits.max_responses_per_ip);
        Self { catalog, limits, slots }
    }
}

impl Default for Recordings {
    fn default() -> Self {
        Self::new(Arc::new(NoRecordings), PlaybackLimits::default())
    }
}

/// Where a request came in, which the addresses a `list` writes follow.
#[derive(Debug, Clone)]
pub(crate) struct Origin {
    /// `http` or `https`.
    pub(crate) scheme: &'static str,
    /// The request's `Host`.
    pub(crate) host: String,
    /// The path before `list` and `get`: empty on the playback listener,
    /// `/api/recordings` (after `api.base_path`) on the API.
    pub(crate) prefix: String,
}

/// Longest `Host` an address of a `list` repeats.
const MAX_HOST_BYTES: usize = 255;

/// Where a request of `extensions` and `headers` came in: `https` when its
/// connection is TLS, or a trusted proxy of the listener says so
/// (`X-Forwarded-Proto`, as MediaMTX reads it).
pub(crate) fn came_in(state: &ApiState, extensions: &Extensions, headers: &HeaderMap, prefix: String) -> Origin {
    let peer = extensions.get::<ConnectInfo<PeerAddr>>().map(|ConnectInfo(peer)| peer);
    let proxied = peer.and_then(|p| p.socket).is_some_and(|socket| state.trusted_proxies.contains(socket.ip()));
    let forwarded = headers.get("x-forwarded-proto").filter(|_| proxied).and_then(|v| v.to_str().ok());
    let scheme = match forwarded {
        Some("https") => "https",
        Some("http") => "http",
        _ if peer.is_some_and(|p| p.tls) => "https",
        _ => "http",
    };
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .filter(|host| {
            host.len() <= MAX_HOST_BYTES && host.bytes().all(|b| b.is_ascii_alphanumeric() || b".-_:[]%".contains(&b))
        })
        .unwrap_or_default()
        .to_owned();
    Origin { scheme, host, prefix }
}

/// An error as MediaMTX writes it; the reason redacted as every answer is.
pub(crate) fn refused(status: StatusCode, message: &str) -> Response {
    let body = error_json(&oxrtc_core::spec::redact(message));
    answer(status, body)
}

fn answer(status: StatusCode, body: String) -> Response {
    (status, [(header::CONTENT_TYPE, HeaderValue::from_static(JSON))], body).into_response()
}

/// The answer to what a catalog could not give.
fn unanswered(name: &str, error: &CatalogError) -> Response {
    let status = match error {
        CatalogError::NoSegments => StatusCode::NOT_FOUND,
        CatalogError::Refused(_) => StatusCode::BAD_REQUEST,
        CatalogError::Failed(reason) => {
            tracing::warn!(stream = %name, "api: recordings failed: {}", oxrtc_core::spec::redact(reason));
            StatusCode::INTERNAL_SERVER_ERROR
        }
    };
    refused(status, &error.to_string())
}

/// The query and the stream it names, or the refusal. Boxed: a `Response` is
/// over the usual size of an `Err` and this one is read on every request.
fn named(query: Option<&str>) -> Result<(Params, String), Box<Response>> {
    let bad = |why: String| Box::new(refused(StatusCode::BAD_REQUEST, &why));
    let params = Params::parse(query.unwrap_or_default()).map_err(bad)?;
    let name = params.name().map_err(bad)?;
    Ok((params, name))
}

/// Whether `name` is a stream: one of the hub's, or one whose recordings are
/// still kept. Refuses otherwise, as MediaMTX refuses a path it has no
/// configuration for.
async fn known(state: &ApiState, name: &str) -> Result<(), Box<Response>> {
    if query::recordable(name) && (state.hub.get(name).is_some() || state.recordings.catalog.knows(name).await) {
        return Ok(());
    }
    Err(Box::new(refused(StatusCode::BAD_REQUEST, &query::not_configured(name))))
}

/// Names the next page of a long answer, as RFC 8288 does: `target` is an
/// absolute address.
fn add_next(response: &mut Response, target: &str) {
    if let Ok(link) = HeaderValue::from_str(&format!("<{target}>; rel=\"next\"")) {
        response.headers_mut().insert(header::LINK, link);
    }
}

/// The refusal of a range with nothing in it.
fn nothing() -> Response {
    refused(StatusCode::NOT_FOUND, NO_SEGMENTS)
}
