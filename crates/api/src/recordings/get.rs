//! `get`: the media of a range of a stream's recordings, chunked, pulled from
//! the catalog as the client reads, under a slot (`playback.max_responses`).

use std::io;
use std::net::SocketAddr;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use futures_util::StreamExt;
use oxrtc_core::CancellationToken;
use oxrtc_playback::{Chunks, Cut};

use super::{known, named, nothing, refused, unanswered};
use crate::ApiState;
use crate::slots::Slot;

/// `GET /api/recordings/get`.
pub(crate) async fn get(State(state): State<ApiState>, request: Request) -> Response {
    let (remote, shutdown) = of(&request);
    send(&state, request.uri().query(), remote, shutdown).await
}

/// What a `get` needs of its connection: the address its slot counts it
/// under, and the token of the server's stop.
pub(crate) fn of(request: &Request) -> (Option<SocketAddr>, CancellationToken) {
    let shutdown = request.extensions().get::<crate::ws::Shutdown>().map(|s| s.0.clone()).unwrap_or_default();
    (crate::mp4::remote(request.extensions()), shutdown)
}

/// The answer to a `get` of `query`.
pub(crate) async fn send(
    state: &ApiState,
    query: Option<&str>,
    remote: Option<SocketAddr>,
    shutdown: CancellationToken,
) -> Response {
    let (params, name) = match named(query) {
        Ok(named) => named,
        Err(refusal) => return *refusal,
    };
    // MediaMTX reads the times before it asks whether there is such a stream.
    let mut cut = match params.get() {
        Ok(cut) => cut,
        Err(why) => return refused(StatusCode::BAD_REQUEST, &why),
    };
    if let Err(refusal) = known(state, &name).await {
        return *refusal;
    }
    if cut.duration_ns < 0 {
        return nothing();
    }
    let longest = i64::try_from(state.recordings.limits.max_duration.as_nanos()).unwrap_or(i64::MAX);
    cut.duration_ns = cut.duration_ns.min(longest);
    let Some(slot) = state.recordings.slots.try_open(remote) else {
        return refused(StatusCode::SERVICE_UNAVAILABLE, "too many recordings are being sent");
    };
    let media = match state.recordings.catalog.get(&name, &cut).await {
        Ok(media) => media,
        Err(error) => return unanswered(&name, &error),
    };
    let body = Body::from_stream(held(media.body, slot, shutdown, name));
    response(body, media.content_type, &cut)
}

fn response(body: Body, content_type: &'static str, cut: &Cut) -> Response {
    let mut response = body.into_response();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    // As MediaMTX says of what it streams: no byte range of it.
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("none"));
    if let Some(filename) = &cut.filename {
        headers.insert(header::CONTENT_DISPOSITION, crate::mp4::disposition(filename));
    }
    response
}

/// What a body holds while it is sent; dropped (the client gone), it frees
/// the slot and the catalog's reader.
struct Held {
    chunks: Chunks,
    shutdown: CancellationToken,
    name: String,
    _slot: Slot,
}

/// The catalog's chunks, each pulled when the one before has been taken. A
/// failure, or the server stopping, breaks the body off, so that the client
/// knows it is not whole (MediaMTX ends it as though it were).
fn held(
    chunks: Chunks,
    slot: Slot,
    shutdown: CancellationToken,
    name: String,
) -> impl futures_util::Stream<Item = io::Result<Bytes>> + Send {
    let held = Held { chunks, shutdown, name, _slot: slot };
    futures_util::stream::unfold(Some(held), |held| async move {
        let mut held = held?;
        let next = tokio::select! {
            () = held.shutdown.cancelled() => Some(Err(io::Error::other("the server is stopping"))),
            next = held.chunks.next() => next,
        };
        match next? {
            Ok(chunk) => Some((Ok(chunk), Some(held))),
            Err(error) => {
                let reason = oxrtc_core::spec::redact(&error.to_string());
                tracing::warn!(stream = %held.name, "api: a recording was broken off: {reason}");
                Some((Err(error), None))
            }
        }
    })
}
