//! The session resource a WHEP offer's answer names in `Location`
//! (`/api/webrtc/<id>`): `PATCH` trickles remote candidates, `DELETE` ends the
//! session (RFC 9725). Both are routes of the same authenticated router, under
//! the same connection limits per address as the offer itself.

use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};

use crate::ApiState;
use crate::backend::{IceRestart, ResourceError, WebRtcAnswerer};
use crate::routes::{MAX_BODY_BYTES, Reply, text};

/// The media type of a `PATCH` body.
pub const TRICKLE_CONTENT_TYPE: &str = "application/trickle-ice-sdpfrag";

/// The longest prefix `X-Forwarded-Prefix` may give.
const MAX_PREFIX_BYTES: usize = 128;

/// The path under which a reverse proxy serves this API, from the
/// `X-Forwarded-Prefix` it sets (`/oxrtc` for `https://host/oxrtc/api/...`),
/// so that the `Location` of an answer names the session where the client
/// can reach it. One header, an absolute path of `A-Z a-z 0-9 - . _ ~` in
/// segments that are neither empty nor `.` nor `..`, at most 128 bytes, a
/// trailing `/` left out; anything else, or none, is no prefix. The header
/// only shapes the answer to the request that carries it.
pub(crate) fn forwarded_prefix(headers: &HeaderMap) -> String {
    let mut values = headers.get_all("x-forwarded-prefix").iter();
    let (Some(value), None) = (values.next(), values.next()) else { return String::new() };
    let Ok(prefix) = value.to_str() else { return String::new() };
    let prefix = prefix.trim();
    let prefix = prefix.strip_suffix('/').unwrap_or(prefix);
    let segments_fine = prefix.strip_prefix('/').is_some_and(|rest| {
        rest.split('/').all(|segment| {
            !segment.is_empty()
                && segment != "."
                && segment != ".."
                && segment.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
        })
    });
    if segments_fine && prefix.len() <= MAX_PREFIX_BYTES { prefix.to_owned() } else { String::new() }
}

/// The path under which this API is reached from outside: what a proxy says
/// it serves it under (`X-Forwarded-Prefix`), then `api.base_path`.
pub(crate) fn public_prefix(state: &ApiState, headers: &HeaderMap) -> String {
    format!("{}{}", forwarded_prefix(headers), state.base_path)
}

/// The path of the resource of session `id`, as `Location` gives it, under
/// the proxy's `prefix` (empty without one).
pub(crate) fn location(prefix: &str, id: &str) -> String {
    format!("{prefix}/api/webrtc/{id}")
}

/// An id shaped like one this server makes: anything else cannot name a
/// session, and is `404` before the WebRTC egress is asked.
fn plausible(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// `path` as a log line may carry it: the id of a session resource is a
/// capability, so the segment after `/api/webrtc/`, or after `whip` and `whep`
/// in MediaMTX's layout, is elided (`ice` is a route of its own, not an id).
pub(crate) fn loggable(path: &str) -> &str {
    match path.strip_prefix("/api/webrtc/") {
        Some(rest) if rest != "ice" => "/api/webrtc/{id}",
        Some(_) => path,
        None => match path.rsplit_once('/') {
            Some((head, id)) if !id.is_empty() && head.ends_with("/whip") => "/{name}/whip/{id}",
            Some((head, id)) if !id.is_empty() && head.ends_with("/whep") => "/{name}/whep/{id}",
            _ => path,
        },
    }
}

fn refused(error: ResourceError) -> axum::response::Response {
    match error {
        ResourceError::NotFound => text(StatusCode::NOT_FOUND, "session not found"),
        ResourceError::Bad(reason) => text(StatusCode::BAD_REQUEST, reason),
        ResourceError::Unsupported(reason) => text(StatusCode::NOT_IMPLEMENTED, reason),
    }
    .into_response()
}

fn answerer(state: &ApiState) -> Result<std::sync::Arc<dyn WebRtcAnswerer>, crate::routes::Fail> {
    state.answerer.clone().ok_or_else(|| text(StatusCode::NOT_IMPLEMENTED, "webrtc is not enabled"))
}

/// Whether `value` is the trickle media type, parameters (`; charset=...`) and
/// case aside.
fn is_trickle(value: &str) -> bool {
    value.split(';').next().is_some_and(|kind| kind.trim().eq_ignore_ascii_case(TRICKLE_CONTENT_TYPE))
}

/// `PATCH /api/webrtc/<id>`: remote candidates the offer did not carry (`204`),
/// or an ICE restart (`200`).
pub(crate) async fn patch(State(state): State<ApiState>, Path(id): Path<String>, request: Request) -> Reply {
    let answerer = answerer(&state)?;
    let sent = request.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(is_trickle);
    // Refused on the head, the body unread: the listener closes in two steps
    // (`linger.rs`), so the refusal is not lost to a reset whatever the route.
    if !sent {
        return Err(text(StatusCode::UNSUPPORTED_MEDIA_TYPE, format!("the body is {TRICKLE_CONTENT_TYPE}")));
    }
    if !plausible(&id) {
        return Err(text(StatusCode::NOT_FOUND, "session not found"));
    }
    let body = axum::body::to_bytes(request.into_body(), MAX_BODY_BYTES)
        .await
        .map_err(|_| text(StatusCode::PAYLOAD_TOO_LARGE, "fragment too large"))?;
    let fragment = String::from_utf8(body.to_vec()).map_err(|_| text(StatusCode::BAD_REQUEST, "not UTF-8"))?;
    match answerer.trickle(id, fragment).await {
        Ok(done) => Ok(patched(done)),
        Err(error) => Ok(refused(error)),
    }
}

/// The answer of a `PATCH` that was taken: `204` for candidates, `200` with
/// the server's new fragment for an ICE restart (as MediaMTX 1.21.3).
pub(crate) fn patched(done: Option<IceRestart>) -> Response {
    let Some(restart) = done else { return StatusCode::NO_CONTENT.into_response() };
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, TRICKLE_CONTENT_TYPE)
        .header(header::ETAG, format!("\"{}\"", restart.ufrag))
        .body(axum::body::Body::from(restart.fragment))
        .unwrap_or_else(|_| text(StatusCode::INTERNAL_SERVER_ERROR, "response").into_response())
}

/// `DELETE /api/webrtc/<id>`: the session ends at once. `200`.
pub(crate) async fn delete(State(state): State<ApiState>, Path(id): Path<String>) -> Reply {
    let answerer = answerer(&state)?;
    if !plausible(&id) {
        return Err(text(StatusCode::NOT_FOUND, "session not found"));
    }
    match answerer.close(id).await {
        Ok(()) => {
            tracing::debug!("api: webrtc session closed by its client");
            Ok(StatusCode::OK.into_response())
        }
        Err(error) => Ok(refused(error)),
    }
}

/// The headers of a `201` answer to an offer: its media type, the resource of
/// the session, and what that resource takes.
pub(crate) fn created(answer: crate::backend::Answered, prefix: &str) -> Response {
    Response::builder()
        .status(StatusCode::CREATED)
        .header(header::CONTENT_TYPE, "application/sdp")
        .header(header::LOCATION, location(prefix, &answer.resource))
        .header("Accept-Patch", TRICKLE_CONTENT_TYPE)
        .body(axum::body::Body::from(answer.sdp))
        .unwrap_or_else(|_| text(StatusCode::INTERNAL_SERVER_ERROR, "response").into_response())
}
