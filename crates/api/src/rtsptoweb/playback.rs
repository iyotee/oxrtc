//! RTSPtoWeb's playback addresses for the ids this server's streams have
//! (HASSHM2): a player written for it reads `/stream/<id>/channel/0/hls/live/
//! index.m3u8` (and `hlsll/...`), and gets this server's own HLS session of
//! that stream. They are `307` redirects, not a second HLS: the playlist, its
//! parts and segments are `/api/stream.m3u8`'s and `/api/hls/...`'s, whose
//! addresses are relative to the playlist and so follow the redirect.

use axum::Router;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::Response;
use axum::routing::get;

use super::answers;
use super::forms;
use crate::ApiState;

/// The playback routes: classic and Low-Latency HLS, both this server's one
/// session kind (its playlist carries the parts a client that asks for them
/// reads, and is a plain one to a client that does not).
pub fn router() -> Router<ApiState> {
    Router::new()
        .route("/stream/{id}/channel/{channel}/hls/live/index.m3u8", get(hls))
        .route("/stream/{id}/channel/{channel}/hlsll/live/index.m3u8", get(hls))
}

async fn hls(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Path((id, channel)): Path<(String, String)>,
) -> Response {
    if let Err(stop) = super::routes::checked_id(&id).and_then(|()| super::routes::checked_channel(&channel)) {
        return stop.into();
    }
    let name = forms::stream_name(&id);
    if state.hub.get(&name).is_none() {
        return answers::fail(StatusCode::NOT_FOUND, "stream not found");
    }
    state.rtsp_to_web.registry.touch(&id);
    let prefix = crate::resource::public_prefix(&state, &headers);
    Response::builder()
        .status(StatusCode::TEMPORARY_REDIRECT)
        .header(header::LOCATION, format!("{prefix}/api/stream.m3u8?src={name}"))
        .header(header::CACHE_CONTROL, "no-store")
        .body(axum::body::Body::empty())
        .unwrap_or_else(|_| answers::fail(StatusCode::INTERNAL_SERVER_ERROR, "response"))
}
