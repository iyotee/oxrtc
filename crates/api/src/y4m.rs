//! `GET /api/stream.y4m` (P7), go2rtc's: a stream's picture as raw video,
//! YUV4MPEG2, chunked, for `ffplay`, OpenCV or a machine-vision pipeline.
//!
//! The picture is decoded by one FFmpeg per reader (`oxrtc_ffmpeg::RawVideo`:
//! go2rtc serves only a stream that is raw already, `ffmpeg:camera#raw`), so
//! the readers are few: the processes at once ([`MAX_READERS`]) and each
//! address's ([`MAX_READERS_PER_IP`]). `width`, `height` and `rotate` shape
//! the picture as they do `frame.jpeg`'s; `format` (`gray8`, `yuv420p`,
//! `yuv422p`, `yuv444p`: go2rtc's `raw/` templates), `fps` and `start` are
//! oxrtc's (F16 FFRAW3), held to `api.y4m_max_pixels` and `api.y4m_max_fps`.
//! Nothing is sent before FFmpeg's first bytes, so a stream with no picture is
//! an error, not an empty file, and a response that writes nothing for the
//! listener's idle time ends.

use axum::extract::{Request, State};
use axum::http::StatusCode;
use oxrtc_core::raw_video::{DEFAULT_FPS, DEFAULT_MAX_PIXELS, PixelFormat, RawOptions};

use crate::backend::{RawChunks, RawVideoError};
use crate::rawout::{self, Next, Piece, Producer, RawBody};
use crate::routes::{Fail, Query, Reply, text};
use crate::unread::{Ignored, Route, whole};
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

/// What a request may ask of the file: the configuration's bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Limits {
    /// `api.y4m_max_pixels`.
    pub(crate) max_pixels: u64,
    /// `api.y4m_max_fps`.
    pub(crate) max_fps: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self { max_pixels: DEFAULT_MAX_PIXELS, max_fps: DEFAULT_FPS }
    }
}

/// What the query asks of the file, and what it set aside. A `format` or an
/// `fps` that is not one of the values, and a size over the bound, are `400`
/// that names the key to read or raise (neither is go2rtc's, so no answer of
/// go2rtc's is to be kept); `width`, `height` and `rotate` are read as
/// `frame.jpeg` reads them.
pub(crate) fn options(query: &Query, limits: Limits) -> Result<(RawOptions, Vec<Ignored>), Fail> {
    let (shaped, ignored) = snapshot::asked(query);
    let refuse = |what: String| text(StatusCode::BAD_REQUEST, what);
    let mut options = RawOptions { max_pixels: limits.max_pixels, ..RawOptions::new(shaped.shape) };
    options.fps = limits.max_fps.min(DEFAULT_FPS);
    if let Some(value) = query.first("format") {
        let names: Vec<&str> = PixelFormat::ALL.iter().map(|f| f.as_str()).collect();
        options.format = Some(
            PixelFormat::parse(value)
                .ok_or_else(|| refuse(format!("format {value:?} is not one of {}", names.join(", "))))?,
        );
    }
    if let Some(value) = query.first("fps") {
        let rate = whole(value).filter(|n| (1..=u64::from(limits.max_fps)).contains(n));
        options.fps = rate.and_then(|n| u32::try_from(n).ok()).ok_or_else(|| {
            refuse(format!("fps {value:?} is not a whole number from 1 to {} (api.y4m_max_fps)", limits.max_fps))
        })?;
    }
    if let (Some(width), Some(height)) = (shaped.shape.width, shaped.shape.height)
        && u64::from(width) * u64::from(height) > limits.max_pixels
    {
        return Err(refuse(format!(
            "{width}x{height} is over api.y4m_max_pixels ({} pixels): ask less or raise the key",
            limits.max_pixels
        )));
    }
    Ok((options, ignored))
}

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
    let (options, ignored) = options(&query, state.y4m_limits)?;
    state.unread.report(Route::StreamY4m, asked.stream.name(), &ignored);
    let slot = state
        .y4m
        .try_open_as(asked.remote, "y4m response")
        .ok_or_else(|| text(StatusCode::SERVICE_UNAVAILABLE, "too many y4m responses"))?;
    let name = asked.stream.name().to_owned();
    let made = tokio::select! {
        () = asked.shutdown.cancelled() => return Err(failed(&name, "the server is stopping")),
        made = raw.y4m(asked.stream.clone(), options, asked.tag.clone()) => made,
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

#[cfg(test)]
#[path = "y4m_tests.rs"]
mod tests;
