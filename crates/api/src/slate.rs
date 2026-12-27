//! The maintenance slate (F24P3, D215): `POST /api/slate?src=garden&text=BACK%20AT%205&for=3600`
//! shows a slate on a stream whatever its source does, `DELETE /api/slate?src=garden` lifts
//! it. Neither go2rtc 1.9.15 nor MediaMTX 1.21.3 has the route. Both change what readers
//! see, so both need `api.allow_stream_changes`; a page of another site never calls them
//! (`crate::cross_site`, any method but `GET`).

use std::time::Duration;

use axum::extract::State;
use axum::http::{StatusCode, Uri};
use axum::response::IntoResponse;
use oxrtc_core::GapForce;
use serde::Serialize;

use crate::ApiState;
use crate::routes::{Fail, Query, Reply, json, text};

/// The longest `for=` asks, in seconds.
const MAX_FOR: u64 = 86_400;

#[derive(Serialize)]
struct Shown {
    src: String,
    /// What the slate says, when the request gave a text.
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<String>,
    /// When it ends by itself (RFC 3339), when `for` was given.
    #[serde(skip_serializing_if = "Option::is_none")]
    until: Option<String>,
}

/// `for=`: whole seconds from 1 to 86400; absent, the slate lasts until it is lifted.
fn lasts(value: Option<&str>) -> Result<Option<Duration>, Fail> {
    let Some(value) = value else { return Ok(None) };
    match value.trim().parse::<u64>() {
        Ok(seconds) if (1..=MAX_FOR).contains(&seconds) => Ok(Some(Duration::from_secs(seconds))),
        _ => Err(text(StatusCode::BAD_REQUEST, "for: expected whole seconds from 1 to 86400")),
    }
}

/// `POST /api/slate?src=&text=&for=`: `400` for a bad `text` or `for` (the
/// reason named), `404` for a stream that does not exist, `501` when this
/// build has no slate maker. The same request again changes nothing a reader
/// sees; a text sent while a slate runs is read by the next one.
pub(crate) async fn post(State(state): State<ApiState>, uri: Uri) -> Reply {
    crate::streams::may_change(&state)?;
    let query = Query::of(&uri)?;
    let stream = query.stream(&state)?;
    let force = GapForce { text: query.first("text").map(str::to_owned), lasts: lasts(query.first("for"))? };
    if state.hub.gap_maker().is_none() {
        return Err(text(StatusCode::NOT_IMPLEMENTED, "this build makes no slate"));
    }
    state.hub.force_gap(stream.name(), Some(force)).map_err(|e| text(StatusCode::BAD_REQUEST, e.to_string()))?;
    let set = state.hub.forced_gap(stream.name());
    tracing::info!(stream = stream.name(), "api: maintenance slate set");
    Ok(json(&Shown {
        src: stream.name().to_owned(),
        text: set.as_ref().and_then(|f| f.text.clone()),
        until: set.and_then(|f| f.until).map(crate::hls::playlist::rfc3339),
    }))
}

/// `DELETE /api/slate?src=`: lifts it; `404` for a stream that does not
/// exist, `200` when none was set. The stream is handed back at its source's
/// next keyframe.
pub(crate) async fn delete(State(state): State<ApiState>, uri: Uri) -> Reply {
    crate::streams::may_change(&state)?;
    let query = Query::of(&uri)?;
    let stream = query.stream(&state)?;
    state.hub.force_gap(stream.name(), None).map_err(|e| text(StatusCode::BAD_REQUEST, e.to_string()))?;
    tracing::info!(stream = stream.name(), "api: maintenance slate lifted");
    Ok(StatusCode::OK.into_response())
}
