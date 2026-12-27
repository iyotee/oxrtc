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

use axum::extract::{Request, State};
use axum::http::StatusCode;

use crate::backend::{RawChunks, RawVideoError};
use crate::rawout::{self, Next, Piece, Producer, RawBody};
use crate::routes::{Fail, Query, Reply, text};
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
    rawout::failed(name, "stream.y4m", StatusCode::INTERNAL_SERVER_ERROR, reason)
}

/// `GET /api/stream.y4m`: answered once FFmpeg's first bytes are there. The
/// request, the body and its ends are the raw routes' own ([`rawout`]); the
/// slot is the raw video's, much smaller than the MP4 responses' (an FFmpeg
/// decodes for each).
pub(crate) async fn stream_y4m(State(state): State<ApiState>, request: Request) -> Reply {
    let query = Query::of(request.uri())?;
    let Some(raw) = state.raw.clone() else {
        return Err(text(StatusCode::NOT_IMPLEMENTED, "no raw video on this server"));
    };
    let asked = rawout::asked(&state, &request, &query, false, CONSUMER_KIND)?;
    let (shaped, _) = snapshot::asked(&query);
    let slot = state
        .y4m
        .try_open_as(asked.remote, "y4m response")
        .ok_or_else(|| text(StatusCode::SERVICE_UNAVAILABLE, "too many y4m responses"))?;
    let name = asked.stream.name().to_owned();
    let made = tokio::select! {
        () = asked.shutdown.cancelled() => return Err(failed(&name, "the server is stopping")),
        made = raw.y4m(asked.stream.clone(), shaped.shape, asked.tag.clone()) => made,
    };
    let mut chunks = made.map_err(|error| match error {
        RawVideoError::Busy => text(StatusCode::SERVICE_UNAVAILABLE, error.to_string()),
        other => failed(&name, &other.to_string()),
    })?;
    let first = chunks.next().await.ok_or_else(|| failed(&name, "ffmpeg wrote nothing"))?;
    tracing::debug!(stream = %name, "api: stream.y4m started");
    let mut body = RawBody::new(Chunks(chunks), &state, &asked, "stream.y4m", slot, None);
    body.head(first);
    Ok(body.response(CONTENT_TYPE, asked.filename))
}

/// FFmpeg's output, as the raw body takes it. Dropped (the client gone, the
/// server stopping), it ends FFmpeg.
struct Chunks(Box<dyn RawChunks>);

impl Producer for Chunks {
    async fn next(&mut self) -> Next {
        match self.0.next().await {
            Some(bytes) => Next::Pieces(vec![Piece { bytes, at: std::time::Duration::ZERO }]),
            None => Next::End("the file ended".to_owned()),
        }
    }
}
