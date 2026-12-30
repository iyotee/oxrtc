//! MediaMTX's layout for what [`crate::mediamtx_paths`]'s one-segment routes
//! cannot take (N-PATHS-REGEX PE3): a name with slashes
//! (`/live/cam1/whep`, `/live/cam1/whep/<id>`), and the HLS address
//! `/<name>/index.m3u8` of a name of any depth.
//!
//! One reading ([`deep`]) serves both the authorization lookup
//! (`crate::authz`) and the router's fallback, so the name that is checked is
//! the name that is served. Nothing is percent-decoded: a path with a `%` is
//! no name.

use axum::body::Body;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use oxrtc_core::paths::{RouteTail, split_route_tail};

use crate::ApiState;
use crate::routes::text;

/// The longest name, slashes included, as a client of the RTSP server may
/// write one.
const MAX_PATH: usize = 256;

/// Whether `name` may be a stream's name in a URL of this layout: segments of
/// letters, digits, `-`, `_`, `.`, none empty or a dot segment, the first
/// none of another route's.
pub(crate) fn usable_path(name: &str) -> bool {
    let grammar = |segment: &str| {
        !matches!(segment, "" | "." | "..")
            && segment.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
    };
    name.len() <= MAX_PATH
        && name.split('/').all(grammar)
        && !name.split('/').next().is_some_and(crate::mediamtx_pages::reserved)
}

/// Whether `name` is a usable name with slashes: what a one-segment route's
/// handler also takes when the fallback hands it one.
pub(crate) fn deep_name(name: &str) -> bool {
    name.contains('/') && usable_path(name)
}

/// `path` as a route of a name with slashes. `None` for a one-segment name
/// (its routes are the router's own).
pub(crate) fn deep(path: &str) -> Option<RouteTail<'_>> {
    split_route_tail(path, &["whip", "whep", "index.m3u8"], &["whip", "whep"]).filter(|tail| deep_name(tail.name))
}

/// The authorization row's pattern `tail` stands for.
pub(crate) fn pattern(tail: &RouteTail<'_>) -> &'static str {
    match (tail.action, tail.id.is_some()) {
        ("whip", false) => "/{name}/whip",
        ("whip", true) => "/{name}/whip/{id}",
        ("whep", false) => "/{name}/whep",
        ("whep", true) => "/{name}/whep/{id}",
        _ => "/{name}/index.m3u8",
    }
}

/// The router's fallback: a route of a name with slashes, else `404`. An
/// offer is under the deadline its one-segment route has.
pub(crate) async fn fallback(State(state): State<ApiState>, request: Request) -> Response {
    let path = request.uri().path().to_owned();
    let Some(tail) = deep(&path).filter(|_| state.mediamtx_routes) else {
        return text(StatusCode::NOT_FOUND, "not found").into_response();
    };
    let name = tail.name.to_owned();
    let deadline = state.timeouts.slow();
    let answer = async move {
        use crate::mediamtx_paths as layout;
        let (action, id) = (tail.action, tail.id.map(str::to_owned));
        let method = request.method().clone();
        match (action, id) {
            ("whip", None) => layout::whip(State(state), Path(name), request).await,
            ("whep", None) => layout::whep(State(state), Path(name), request).await,
            ("whip", Some(id)) if method == Method::PATCH => {
                layout::patch_whip(State(state), Path((name, id)), request).await
            }
            ("whep", Some(id)) if method == Method::PATCH => {
                layout::patch_whep(State(state), Path((name, id)), request).await
            }
            ("whip", Some(id)) if method == Method::DELETE => layout::delete_whip(State(state), Path((name, id))).await,
            ("whep", Some(id)) if method == Method::DELETE => layout::delete_whep(State(state), Path((name, id))).await,
            ("index.m3u8", None) if method == Method::GET || method == Method::HEAD => {
                playlist(&state, &name, request.uri(), request.headers())
            }
            _ => text(StatusCode::NOT_FOUND, "not found").into_response(),
        }
    };
    tokio::time::timeout(deadline, answer)
        .await
        .unwrap_or_else(|_| text(StatusCode::REQUEST_TIMEOUT, "request timed out").into_response())
}

/// `GET /<name>/index.m3u8` of a one-segment name.
pub(crate) async fn index(
    State(state): State<ApiState>,
    Path(name): Path<String>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    playlist(&state, &name, &uri, &headers)
}

/// MediaMTX's HLS address: a `307` to this server's own HLS session of the
/// stream, not a second HLS (the playlist's addresses are relative to it and
/// so follow). A query that names no media asks for fragmented MP4 with AAC
/// and Opus, what MediaMTX's HLS carries; one that does is kept as written.
/// Its `src` never replaces the name of the path.
fn playlist(state: &ApiState, name: &str, uri: &Uri, headers: &HeaderMap) -> Response {
    if !usable_path(name) {
        return text(StatusCode::NOT_FOUND, "not found").into_response();
    }
    if state.hub.get(name).is_none() {
        return text(StatusCode::NOT_FOUND, "stream not found").into_response();
    }
    let prefix = crate::resource::public_prefix(state, headers);
    let target = format!("{prefix}/api/stream.m3u8?src={name}&{}", media_query(uri.query().unwrap_or_default()));
    Response::builder()
        .status(StatusCode::TEMPORARY_REDIRECT)
        .header(header::LOCATION, target)
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::empty())
        .unwrap_or_else(|_| text(StatusCode::INTERNAL_SERVER_ERROR, "response").into_response())
}

/// The client's query without its `src`, with the default media when it names
/// none.
fn media_query(raw: &str) -> String {
    let key = |pair: &str| form_urlencoded::parse(pair.as_bytes()).next().map(|(k, _)| k.into_owned());
    let mut kept: Vec<&str> = raw.split('&').filter(|pair| key(pair).is_some_and(|k| k != "src")).collect();
    if !kept.iter().any(|pair| key(pair).is_some_and(|k| matches!(k.as_str(), "mp4" | "video" | "audio"))) {
        kept.extend(["video", "audio=aac,opus"]);
    }
    kept.join("&")
}

#[cfg(test)]
#[path = "mediamtx_deep_tests.rs"]
mod tests;
