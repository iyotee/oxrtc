//! The configuration through JSON, stream by stream (F21G3, D148):
//! `/api/v1/config/streams` (list, read, replace, merge-patch, delete),
//! `/api/v1/config/history`, `POST /api/v1/config/rollback` and
//! `POST /api/v1/config/validate`.
//!
//! What neither reference has, and this does:
//!
//! - **Optimistic concurrency.** Every read carries an `ETag`; `PUT`, `PATCH`
//!   and `DELETE` take `If-Match` (and `PUT` `If-None-Match: *`) and answer
//!   `412` with the current tag when the object changed meanwhile. go2rtc and
//!   MediaMTX: the last write wins, silently.
//! - **A history and a rollback.** The last [`history::KEEP`] changes, who
//!   made them, which keys they touched and what each held before, are kept
//!   in memory; a rollback is one more validated, atomic change, itself in
//!   the history.
//! - **Nothing half done.** A change is validated whole before anything is
//!   touched, applied in one turn under one lock, and undone if the file
//!   refuses it.
//!
//! The routes sit behind the router's authentication and the quick-route
//! deadline; a write asks [`crate::control_v1::authz`] for
//! `allow_stream_changes`, answers at the pace of `kick` (30 a second per
//! address), and with `?persist=true` also needs `api.allow_config_write`.
//! Sources are never shown with their credentials; a source sent back as it
//! was read keeps its password (`crate::streams::restore_redacted`).

pub(crate) mod history;
pub(crate) mod merge;
pub(crate) mod model;
pub(crate) mod options;
pub(crate) mod rollback;
pub(crate) mod streams;
pub(crate) mod validate;
pub(crate) mod write;

use std::net::IpAddr;
use std::sync::Mutex;

use axum::Router;
use axum::body::Bytes;
use axum::extract::Request;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use oxrtc_core::CancellationToken;

use crate::ApiState;
use crate::control_v1::{V1Error, fail as v1_fail};

/// What the configuration routes share: the keyed hash of the ETags, the
/// history, the lock that makes a check and its change one step.
#[derive(Debug, Default)]
pub(crate) struct Shared {
    pub(crate) tagger: model::Tagger,
    pub(crate) history: Mutex<history::History>,
    pub(crate) turn: tokio::sync::Mutex<()>,
    /// What the preloads a request sets are asked again under; never cancelled
    /// by a request (the preload registry ends them at shutdown).
    pub(crate) stop: CancellationToken,
}

/// A failed configuration request: MediaMTX's error shape, or the `412` that
/// also names the object's current tag.
#[derive(Debug)]
pub(crate) enum ConfigError {
    Plain(V1Error),
    Stale(Option<String>),
}

impl From<V1Error> for ConfigError {
    fn from(error: V1Error) -> Self {
        Self::Plain(error)
    }
}

impl IntoResponse for ConfigError {
    fn into_response(self) -> Response {
        match self {
            Self::Plain(error) => error.into_response(),
            Self::Stale(tag) => {
                let mut response = v1_fail(
                    StatusCode::PRECONDITION_FAILED,
                    "the object is not the one the precondition names: read it again",
                )
                .into_response();
                if let Some(value) = tag.and_then(|t| HeaderValue::from_str(&t).ok()) {
                    response.headers_mut().insert(header::ETAG, value);
                }
                response
            }
        }
    }
}

pub(crate) type Answer = Result<Response, ConfigError>;

/// A refusal with a status and a message (redacted).
pub(crate) fn refuse(status: StatusCode, message: impl AsRef<str>) -> ConfigError {
    ConfigError::Plain(v1_fail(status, message))
}

/// Every `/api/v1/config/*` route, merged into [`crate::routes::router`].
pub(crate) fn router() -> Router<ApiState> {
    Router::new()
        .route("/api/v1/config/streams", get(streams::list))
        .route(
            "/api/v1/config/streams/{name}",
            get(streams::get).put(streams::put).patch(streams::patch).delete(streams::delete),
        )
        .route("/api/v1/config/history", get(history::list))
        .route("/api/v1/config/rollback", post(rollback::rollback))
        .route("/api/v1/config/validate", post(validate::validate))
}

/// What a write asks, read from its headers and query before its body.
#[derive(Debug, Default)]
pub(crate) struct Meta {
    pub(crate) who: String,
    pub(crate) peer: Option<IpAddr>,
    /// `?persist=true`: also write the file.
    pub(crate) persist: bool,
    /// `?dry_run=true`: validate and answer, change nothing.
    pub(crate) dry_run: bool,
    /// `If-Match`: `None` when absent; the tags, or `*`.
    pub(crate) if_match: Option<Vec<String>>,
    /// `If-None-Match`: the tags, or `*`.
    pub(crate) if_none_match: Option<Vec<String>>,
}

impl Meta {
    pub(crate) fn of(request: &Request) -> Result<Self, ConfigError> {
        let query =
            crate::routes::Query::of(request.uri()).map_err(|e| refuse(StatusCode::BAD_REQUEST, e.message()))?;
        let flag = |key: &str| match query.first(key) {
            None => Ok(false),
            Some("true") => Ok(true),
            Some("false") => Ok(false),
            Some(_) => Err(refuse(StatusCode::BAD_REQUEST, format!("{key} must be true or false"))),
        };
        let peer = crate::mp4::remote(request.extensions()).map(|a| a.ip());
        let headers = request.headers();
        let kind = match headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) {
            Some(v) if v.get(..6).is_some_and(|p| p.eq_ignore_ascii_case("bearer")) => "bearer",
            Some(_) => "basic",
            None if headers.contains_key(header::COOKIE) => "session",
            None => "none",
        };
        let address = peer.map_or_else(|| "unknown".to_owned(), |ip| ip.to_string());
        Ok(Self {
            who: format!("{address} ({kind})"),
            peer,
            persist: flag("persist")?,
            dry_run: flag("dry_run")?,
            if_match: tags(headers, &header::IF_MATCH),
            if_none_match: tags(headers, &header::IF_NONE_MATCH),
        })
    }
}

/// The entity tags of every header `name`, or `None` when it is absent.
fn tags(headers: &HeaderMap, name: &header::HeaderName) -> Option<Vec<String>> {
    let values: Vec<&str> = headers.get_all(name).iter().filter_map(|v| v.to_str().ok()).collect();
    if !headers.contains_key(name) {
        return None;
    }
    Some(values.iter().flat_map(|v| v.split(',')).map(|t| t.trim().to_owned()).filter(|t| !t.is_empty()).collect())
}

/// The request's body, at most `limit` bytes.
pub(crate) async fn body_of(request: Request, limit: usize) -> Result<Bytes, ConfigError> {
    axum::body::to_bytes(request.into_body(), limit)
        .await
        .map_err(|_| refuse(StatusCode::PAYLOAD_TOO_LARGE, format!("the body is larger than {limit} bytes")))
}

/// The JSON a body holds; `merge_patch` also accepts its own media type.
pub(crate) fn json_of(headers: &HeaderMap, body: &[u8], merge_patch: bool) -> Result<serde_json::Value, ConfigError> {
    if let Some(kind) = headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()) {
        let kind = kind.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
        let accepted = kind == "application/json" || (merge_patch && kind == "application/merge-patch+json");
        if !accepted {
            let allowed =
                if merge_patch { "application/merge-patch+json or application/json" } else { "application/json" };
            return Err(refuse(StatusCode::UNSUPPORTED_MEDIA_TYPE, format!("the body must be {allowed}")));
        }
    }
    serde_json::from_slice(body).map_err(|_| refuse(StatusCode::BAD_REQUEST, "the body is not valid JSON"))
}

/// A path segment percent-encoded for a `Location` header.
pub(crate) fn encode_segment(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    for byte in segment.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use axum::body::Body;

    use super::*;

    fn request(uri: &str, headers: &[(&str, &str)]) -> Request {
        let mut builder = Request::builder().uri(uri);
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        builder.body(Body::empty()).unwrap()
    }

    #[test]
    fn a_write_reads_its_flags_and_its_preconditions() {
        let meta = Meta::of(&request(
            "/x?persist=true&dry_run=false",
            &[("if-match", "\"a\", \"b\""), ("authorization", "Bearer t")],
        ))
        .unwrap();
        assert!(meta.persist && !meta.dry_run);
        assert_eq!(meta.if_match.unwrap(), ["\"a\"", "\"b\""]);
        assert!(meta.if_none_match.is_none());
        assert!(meta.who.ends_with("(bearer)"), "{}", meta.who);
        let refused = Meta::of(&request("/x?persist=maybe", &[])).unwrap_err();
        assert!(matches!(refused, ConfigError::Plain(e) if e.status() == StatusCode::BAD_REQUEST));
    }

    #[test]
    fn json_bodies_are_checked_for_their_media_type() {
        let ok = json_of(&HeaderMap::new(), b"{\"a\":1}", false).unwrap();
        assert_eq!(ok["a"], 1);
        let mut headers = HeaderMap::new();
        headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/merge-patch+json; charset=utf-8"));
        assert!(json_of(&headers, b"{}", true).is_ok());
        assert!(json_of(&headers, b"{}", false).is_err(), "a PUT is not a merge patch");
        assert!(json_of(&HeaderMap::new(), b"{not json", false).is_err());
    }

    #[test]
    fn a_name_is_encoded_for_a_location() {
        assert_eq!(encode_segment("cam-1.a_b~"), "cam-1.a_b~");
        assert_eq!(encode_segment("a b/ü"), "a%20b%2F%C3%BC");
    }
}
