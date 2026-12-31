//! Playing a sound on a camera's speaker and listing what plays (F12C2):
//! `POST /api/ffmpeg`, `GET` and `DELETE /api/talk`, and the half of `POST
//! /api/streams?dst=<stream>&src=` that plays a source into a stream
//! ([`crate::streams::post`] calls [`play_into`]).
//!
//! go2rtc 1.9.15's statuses are kept (`POST /api/ffmpeg`: `405` for another
//! method, `404` for a `dst` that is no stream, `400` for no `file`, `live` or
//! `text` or an input it refuses, `500` for a failure, `200` with no body);
//! oxrtc adds `403` (a local file outside `talk.media_dirs`, a URL the policy
//! bars, `api.allow_talk` off) and `503` (a bound reached, with
//! `Retry-After`). Every route sits behind the API's credential, and a change
//! is refused when the page that sent it is of another site.

use std::net::IpAddr;
use std::sync::Arc;

use axum::Router;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::{delete, get, post};
use oxrtc_core::Stream;
use serde::Serialize;

use crate::routes::{Fail, Query, Reply, json, text};
use crate::talk_play::{Line, start};
use crate::talk_source::{FfmpegFields, from_ffmpeg};
use crate::{ApiState, streams};

/// The route that only lists: no process, no wait.
pub(crate) fn quick() -> Router<ApiState> {
    Router::new().route("/api/talk", get(list))
}

/// The two that stop a sound (quick) and the one that starts it (the probe
/// and the player's start-up wait, so the slow deadline).
pub(crate) fn stop() -> Router<ApiState> {
    Router::new().route("/api/talk", delete(stop_route))
}

/// `POST /api/ffmpeg`: the route that starts a sound.
pub(crate) fn slow() -> Router<ApiState> {
    Router::new().route("/api/ffmpeg", post(ffmpeg))
}

/// Whether sounds may be played on speakers: `api.allow_talk`.
pub(crate) fn may_talk(state: &ApiState) -> Result<(), Fail> {
    if state.settings().permissions.talk { Ok(()) } else { Err(streams::forbidden("allow_talk")) }
}

pub(crate) fn peer_of(request: &Request) -> Option<IpAddr> {
    crate::mp4::remote(request.extensions()).map(|addr| addr.ip())
}

/// `POST /api/ffmpeg?dst=<stream>&file=|live=|url=|text=[&voice=][&lang=][&volume=][&loop=1][&duration=]`.
pub(crate) async fn ffmpeg(State(state): State<ApiState>, request: Request) -> Reply {
    may_talk(&state)?;
    let query = Query::of(request.uri())?;
    let stream = state
        .hub
        .get(query.first("dst").unwrap_or_default())
        .ok_or_else(|| text(StatusCode::NOT_FOUND, "stream not found"))?;
    let fields = FfmpegFields {
        file: query.first("file"),
        live: query.first("live"),
        url: query.first("url"),
        text: query.first("text"),
        voice: query.first("voice"),
        lang: query.first("lang"),
        volume: query.first("volume"),
        looped: query.first("loop"),
        duration: query.first("duration"),
    };
    let wanted = from_ffmpeg(fields).map_err(|refusal| text(StatusCode::BAD_REQUEST, refusal.0))?;
    start(&state, &stream, wanted, peer_of(&request)).await?;
    Ok(StatusCode::OK.into_response())
}

/// The sound half of `POST /api/streams?dst=<stream>&src=<source>`: an empty
/// `src` stops what plays on `dst` (go2rtc's rule), anything else is read and
/// played. The answer is the stream's listing entry, as go2rtc's.
pub(crate) async fn play_into(
    state: &ApiState,
    stream: &Arc<Stream>,
    src: &str,
    peer: Option<IpAddr>,
) -> Result<(), Fail> {
    may_talk(state)?;
    if src.is_empty() {
        state.plays.stop(stream.name());
        return Ok(());
    }
    let wanted = crate::talk_source::from_source(src, |name| state.hub.get(name).is_some())
        .map_err(|refusal| text(StatusCode::BAD_REQUEST, refusal.0))?;
    start(state, stream, wanted, peer).await?;
    Ok(())
}

/// One line of `GET /api/talk`.
#[derive(Debug, Serialize)]
struct LineInfo {
    id: u64,
    /// The stream whose speaker plays it.
    stream: String,
    /// The source of that stream that has the speaker (redacted).
    source: String,
    /// `file`, `live`, `stream` or `text`.
    origin: &'static str,
    /// What is played (redacted).
    input: String,
    /// The format the sound is made in, then the speaker's.
    input_format: String,
    speaker_format: String,
    /// `opening`, `open`, `idle` or `ended`.
    state: &'static str,
    /// Seconds since it started.
    seconds: f64,
    /// Frames and bytes handed to the line, and to the speaker's session.
    packets_in: u64,
    bytes_in: u64,
    packets: u64,
    bytes: u64,
    /// Frames lost to the line's bound, in and out.
    dropped: u64,
    /// Packets a converter made up for a loss, and those too late to play.
    concealed: u64,
    late: u64,
    /// The peak of the last 100 ms, 0 to 32767.
    level: u16,
    /// Frames and bytes queued now.
    queue: usize,
    queue_bytes: usize,
    /// The address that asked.
    #[serde(skip_serializing_if = "Option::is_none")]
    remote: Option<String>,
}

fn info(line: &Line) -> LineInfo {
    let stats = line.handle.stats();
    LineInfo {
        id: line.id,
        stream: line.dst.clone(),
        source: line.handle.source().to_owned(),
        origin: line.origin,
        input: line.input.clone(),
        input_format: line.handle.input_format().name(),
        speaker_format: line.handle.speaker_format().name(),
        state: line.handle.state().as_str(),
        seconds: (line.started.elapsed().as_secs_f64() * 10.0).round() / 10.0,
        packets_in: stats.input.frames,
        bytes_in: stats.input.bytes,
        packets: stats.packets_out,
        bytes: stats.bytes_out,
        dropped: stats.input.dropped + stats.dropped_out,
        concealed: stats.converter.concealed,
        late: stats.converter.late,
        level: stats.converter.peak,
        queue: stats.input.queued_frames,
        queue_bytes: stats.input.queued_bytes,
        remote: line.remote.map(|ip| ip.to_string()),
    }
}

/// `GET /api/talk[?dst=<stream>]`: the sounds playing, oldest first.
async fn list(State(state): State<ApiState>, request: Request) -> Reply {
    let query = Query::of(request.uri())?;
    let only = query.first("dst");
    let lines: Vec<LineInfo> =
        state.plays.all().iter().filter(|line| only.is_none_or(|dst| line.dst == dst)).map(|l| info(l)).collect();
    Ok(json(&lines))
}

/// `DELETE /api/talk?dst=<stream>`: stops what plays on the stream. `200`
/// when nothing played (the call says what it wants: that nothing plays),
/// `404` when `dst` is no stream, `400` without one.
async fn stop_route(State(state): State<ApiState>, request: Request) -> Reply {
    may_talk(&state)?;
    let query = Query::of(request.uri())?;
    let dst =
        query.first("dst").filter(|d| !d.is_empty()).ok_or_else(|| text(StatusCode::BAD_REQUEST, "dst is required"))?;
    if state.hub.get(dst).is_none() {
        return Err(text(StatusCode::NOT_FOUND, "stream not found"));
    }
    state.plays.stop(dst);
    Ok(StatusCode::OK.into_response())
}
