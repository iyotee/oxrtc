//! `GET /api/stream.y4m` (P7), go2rtc's: a stream's picture as raw video,
//! YUV4MPEG2, chunked, for `ffplay`, OpenCV or a machine-vision pipeline.
//!
//! The picture is decoded by one FFmpeg per reader (`oxrtc_ffmpeg::RawVideo`:
//! go2rtc serves only a stream that is raw already, `ffmpeg:camera#raw`), so
//! the readers are few: the processes at once ([`MAX_READERS`]) and each
//! address's ([`MAX_READERS_PER_IP`]). `width`, `height` and `rotate` shape
//! the picture as they do `frame.jpeg`'s. Nothing is sent before FFmpeg's first
//! bytes, so a stream with no picture is an error, not an empty file, and a
//! response that writes nothing for the listener's idle time ends.

use std::convert::Infallible;
use std::time::Duration;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::IntoResponse;
use bytes::Bytes;
use oxrtc_core::{CancellationToken, ConsumerClass, ConsumerTag};

use crate::backend::{RawChunks, RawVideoError};
use crate::routes::{Fail, Query, Reply, text};
use crate::slots::Slot;
use crate::{ApiState, snapshot};

/// go2rtc's name for these consumers, which `/api/streams` lists.
pub const CONSUMER_KIND: &str = "yuv4mpegpipe";

/// The `Content-Type` of `stream.y4m`: go2rtc sets none (Go sniffs `text/plain`
/// from the header line); a file of this format is `video/x-yuv4mpeg`.
pub const CONTENT_TYPE: &str = "video/x-yuv4mpeg";

/// Raw responses open at once, every address together.
pub const MAX_READERS: usize = 4;
/// Raw responses one address keeps open at once.
pub const MAX_READERS_PER_IP: usize = 2;

fn failed(name: &str, reason: &str) -> Fail {
    let fail = text(StatusCode::INTERNAL_SERVER_ERROR, reason);
    tracing::warn!(stream = %name, "api: stream.y4m failed: {}", fail.message());
    fail
}

/// `GET /api/stream.y4m`: answered once FFmpeg's first bytes are there.
pub(crate) async fn stream_y4m(State(state): State<ApiState>, request: Request) -> Reply {
    let query = Query::of(request.uri())?;
    let stream = query.stream(&state)?;
    let Some(raw) = state.raw.clone() else {
        return Err(text(StatusCode::NOT_IMPLEMENTED, "no raw video on this server"));
    };
    let raw_query = request.uri().query().unwrap_or_default();
    let class = ConsumerClass::from_query(raw_query)
        .map_err(|e| text(StatusCode::BAD_REQUEST, e.to_string()))?
        .unwrap_or_default();
    let mut tag = ConsumerTag::new(CONSUMER_KIND).with_class(class).pooled();
    let remote = crate::mp4::remote(request.extensions());
    if let Some(remote) = remote {
        tag = tag.with_remote(remote.to_string());
    }
    if let Some(agent) = request.headers().get(header::USER_AGENT).and_then(|v| v.to_str().ok()) {
        tag = tag.with_user_agent(agent);
    }
    let (asked, _) = snapshot::asked(&query);
    let slot = state
        .y4m
        .try_open_as(remote, "y4m response")
        .ok_or_else(|| text(StatusCode::SERVICE_UNAVAILABLE, "too many y4m responses"))?;
    let shutdown =
        request.extensions().get::<crate::ws::Shutdown>().map_or_else(CancellationToken::new, |s| s.0.clone());
    let name = stream.name().to_owned();
    let made = tokio::select! {
        () = shutdown.cancelled() => return Err(failed(&name, "the server is stopping")),
        made = raw.y4m(stream, asked.shape, tag) => made,
    };
    let mut chunks = made.map_err(|error| match error {
        RawVideoError::Busy => text(StatusCode::SERVICE_UNAVAILABLE, error.to_string()),
        other => failed(&name, &other.to_string()),
    })?;
    let first = chunks.next().await.ok_or_else(|| failed(&name, "ffmpeg wrote nothing"))?;
    tracing::debug!(stream = %name, "api: stream.y4m started");
    let body =
        Chunks { chunks, first: Some(first), silence: state.mp4_limits.silence, shutdown, stream: name, _slot: slot };
    let parts = futures_util::stream::unfold(body, Chunks::next);
    let mut response = Body::from_stream(parts).into_response();
    response.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static(CONTENT_TYPE));
    Ok(response)
}

/// A `stream.y4m` body. Dropped (the client gone, the server stopping), it
/// ends FFmpeg.
struct Chunks {
    chunks: Box<dyn RawChunks>,
    first: Option<Bytes>,
    silence: Duration,
    shutdown: CancellationToken,
    stream: String,
    _slot: Slot,
}

impl Chunks {
    async fn next(mut self) -> Option<(Result<Bytes, Infallible>, Self)> {
        if let Some(first) = self.first.take() {
            return Some((Ok(first), self));
        }
        let chunk = tokio::select! {
            () = self.shutdown.cancelled() => return None,
            next = tokio::time::timeout(self.silence, self.chunks.next()) => match next {
                Ok(Some(chunk)) => chunk,
                Ok(None) => return self.end("the file ended"),
                Err(_) => return self.end("nothing to write for too long"),
            },
        };
        Some((Ok(chunk), self))
    }

    fn end<T>(self, why: &str) -> Option<T> {
        tracing::debug!(stream = %self.stream, "api: stream.y4m ended: {why}");
        None
    }
}
