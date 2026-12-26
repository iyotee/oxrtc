//! The native control API v1 (F21C1, D99): `GET /api/v1/info`, `/streams`
//! and `/streams/{name}`, `/listeners`, `/limits`, and
//! `POST /api/v1/streams/{name}/restart` and `/kick`. Registered in
//! [`crate::routes::router`] behind the same authentication and cross-site
//! guard as the rest of the API, under the quick-route timeout.
//!
//! Every answer is snake_case JSON with `Cache-Control: no-store` (a client
//! must not act on a stale list of streams or listeners); every failure is
//! MediaMTX's own shape, `{"status":"error","error":"..."}`
//! (`internal/api/api.go`'s `writeError`), the message always passed
//! through [`oxrtc_core::spec::redact`] as the go2rtc-compatible routes are
//! (`crate::routes::text`).
//!
//! Every route that changes the server asks [`authz`] for its
//! [`authz::Action`] first: today that reads the `api.allow_*` keys: F20
//! (authentication v2: users, per-action and per-path permissions) replaces
//! its body without touching a route (the seam is the whole contract with
//! it, R7 of `docs/ROADMAP.md`).

pub(crate) mod authz;
pub(crate) mod info;
pub(crate) mod limits;
pub(crate) mod listeners;
pub(crate) mod page;
pub(crate) mod rate;
pub(crate) mod streams;
pub(crate) mod tracks;

use axum::Router;
use axum::body::Body;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use serde::Serialize;

use crate::ApiState;

/// Every `/api/v1/*` route, merged into [`crate::routes::router`] by one
/// line: it carries no authentication or timeout of its own, both of which
/// the caller's layers already give every route under `/api`.
pub(crate) fn router() -> Router<ApiState> {
    Router::new()
        .route("/api/v1/info", get(info::info))
        .route("/api/v1/streams", get(streams::list))
        .route("/api/v1/streams/{name}", get(streams::get))
        .route("/api/v1/streams/{name}/restart", axum::routing::post(streams::restart))
        .route("/api/v1/streams/{name}/kick", axum::routing::post(streams::kick))
        .route("/api/v1/listeners", get(listeners::list))
        .route("/api/v1/limits", get(limits::list))
}

/// A v1 answer that failed: MediaMTX's shape, redacted, never cached. Small
/// on purpose (a status and the message): a handler returns it as the `Err`
/// of its `Result`, and a whole [`Response`] there would make every `Ok` as
/// large.
#[derive(Debug)]
pub(crate) struct V1Error {
    status: StatusCode,
    message: String,
}

impl V1Error {
    /// The message, redacted.
    pub(crate) fn message(&self) -> &str {
        &self.message
    }

    /// What it answers with (the unit tests and the fuzz harness read it).
    #[cfg(any(test, feature = "fuzzing"))]
    pub(crate) fn status(&self) -> StatusCode {
        self.status
    }
}

impl IntoResponse for V1Error {
    fn into_response(self) -> Response {
        #[derive(Serialize)]
        struct ErrorBody<'a> {
            status: &'static str,
            error: &'a str,
        }
        let body = serde_json::to_vec(&ErrorBody { status: "error", error: &self.message }).unwrap_or_default();
        written(self.status, body)
    }
}

/// A failure to answer with: `message` redacted as every message of this API.
pub(crate) fn fail(status: StatusCode, message: impl AsRef<str>) -> V1Error {
    V1Error { status, message: oxrtc_core::spec::redact(message.as_ref()) }
}

/// A v1 answer that succeeded: `value` as JSON, never cached.
pub(crate) fn ok<T: Serialize>(value: &T) -> Response {
    match serde_json::to_vec(value) {
        Ok(body) => written(StatusCode::OK, body),
        Err(_) => fail(StatusCode::INTERNAL_SERVER_ERROR, "serialization failed").into_response(),
    }
}

/// `{"status":"ok"}`, as MediaMTX answers a kick or a restart that ran.
pub(crate) fn ok_status() -> Response {
    written(StatusCode::OK, br#"{"status":"ok"}"#.to_vec())
}

pub(crate) fn written(status: StatusCode, body: Vec<u8>) -> Response {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(body))
        .unwrap_or_else(|_| (StatusCode::INTERNAL_SERVER_ERROR, "response").into_response())
}
