//! Pushes over the API (D87): `POST /api/streams?src=&dst=` adds one (go2rtc's
//! route), `GET /api/publish` lists them and `DELETE /api/publish` stops one
//! (oxrtc only: go2rtc 1.9.15 can neither list nor stop a push).
//!
//! Adding and stopping answer only while `api.allow_stream_changes` holds,
//! as every route that changes the server does; no answer and no log line
//! carries a destination's key.

use axum::extract::State;
use axum::http::{StatusCode, Uri};
use axum::response::IntoResponse;
use oxrtc_core::{PushOrigin, PushSnapshot, SourceSpec};
use serde::Serialize;

use crate::ApiState;
use crate::routes::{Fail, Query, Reply, json, text};

/// One push, as `GET /api/publish` lists it.
#[derive(Debug, Serialize)]
struct Push {
    /// What `DELETE /api/publish?id=` takes.
    id: u64,
    stream: String,
    /// The destination, redacted.
    url: String,
    protocol: &'static str,
    /// `waiting`, `connecting`, `sending` or `retrying`.
    state: &'static str,
    /// Why the last run that failed did, redacted.
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote_addr: Option<String>,
    /// Bytes written to the destination since the push was added.
    bytes: u64,
    /// Since the destination took the run under way.
    #[serde(skip_serializing_if = "Option::is_none")]
    uptime_seconds: Option<u64>,
    /// Runs after the first.
    restarts: u64,
    /// Declared by `publish:` in the file: it comes back with a restart.
    configured: bool,
}

impl From<PushSnapshot> for Push {
    fn from(push: PushSnapshot) -> Self {
        Self {
            id: push.id,
            stream: push.stream,
            url: push.url,
            protocol: push.protocol,
            state: push.state.as_str(),
            error: push.error,
            remote_addr: push.remote,
            bytes: push.bytes,
            uptime_seconds: push.uptime.map(|up| up.as_secs()),
            restarts: push.restarts,
            configured: push.configured,
        }
    }
}

/// Starts pushing `stream` to `destination`, for `POST /api/streams`: `404`
/// when there is no such stream, `400` with the reason when nothing here can
/// push to the destination or a bound is reached. The same push again is
/// `200` and starts nothing.
pub(crate) fn start(state: &ApiState, stream: &str, destination: &str) -> Reply {
    if state.hub.get(stream).is_none() {
        return Err(text(StatusCode::NOT_FOUND, "stream not found"));
    }
    match state.hub.add_push(stream, destination, PushOrigin::Api) {
        Ok(_) => Ok(StatusCode::OK.into_response()),
        Err(refusal) => {
            let reason = refusal.to_string();
            let reason = SourceSpec::parse(destination).map_or(reason.clone(), |to| oxrtc_core::scrub(&reason, &to));
            let fail = text(StatusCode::BAD_REQUEST, format!("streams: {reason}"));
            tracing::warn!(stream, "api: push refused: {}", fail.message());
            Err(fail)
        }
    }
}

/// `GET /api/publish`: every push, in the order they were added.
pub(crate) async fn list(State(state): State<ApiState>) -> Reply {
    let pushes: Vec<Push> = state.hub.pushes().into_iter().map(Push::from).collect();
    Ok(json(&pushes))
}

fn required<'a>(query: &'a Query, key: &str) -> Result<&'a str, Fail> {
    query.first(key).ok_or_else(|| text(StatusCode::BAD_REQUEST, format!("{key} is required")))
}

/// `DELETE /api/publish?src=&dst=`, or `?id=`: stops one push. `dst` is the
/// destination as it was given, or as the listing shows it; when the listing
/// shows several pushes of the stream the same way (two keys of one service)
/// none is stopped, `409`, and `id` names one.
pub(crate) async fn delete(State(state): State<ApiState>, uri: Uri) -> Reply {
    if !state.settings().permissions.stream_changes {
        return Err(crate::streams::forbidden("allow_stream_changes"));
    }
    let query = Query::of(&uri)?;
    let id = match query.first("id") {
        Some(id) => id.parse::<u64>().map_err(|_| text(StatusCode::BAD_REQUEST, "id is a number"))?,
        None => {
            let stream = required(&query, "src")?;
            match state.hub.find_pushes(stream, required(&query, "dst")?).as_slice() {
                [] => return Err(text(StatusCode::NOT_FOUND, "no such push")),
                [one] => *one,
                _ => {
                    return Err(text(
                        StatusCode::CONFLICT,
                        "several pushes of this stream are listed as this destination: stop one with ?id=",
                    ));
                }
            }
        }
    };
    if state.hub.remove_push(id) {
        tracing::info!(push = id, "api: push stopped");
        Ok(StatusCode::OK.into_response())
    } else {
        Err(text(StatusCode::NOT_FOUND, "no such push"))
    }
}
