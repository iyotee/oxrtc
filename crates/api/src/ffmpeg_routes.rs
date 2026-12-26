//! What this server's FFmpeg is and what it can read (F16 FFAPI1, FFAPI2):
//! `GET /api/ffmpeg/devices` and `GET /api/ffmpeg/hardware` in go2rtc's shape
//! (`{"sources":[{"name","info","url"}]}`, an empty list is `404 no sources`),
//! and two routes go2rtc does not have, `GET /api/ffmpeg/files` (the media
//! files under `ffmpeg.allow_files`, in the same shape, so the page's code is
//! shared) and `GET /api/ffmpeg` (the facts the start-up line logs).
//!
//! All four sit behind the router's authentication, loopback included, and
//! read only. The probes are behind [`crate::FfmpegProbes`], which the binary
//! implements; whether the file allows a listing is the binary's answer
//! (`403` naming the key), because the policy is the binary's.
//!
//! A probe starts FFmpeg processes or walks a disk, so a caller is bounded:
//! one probe of each kind at a time (a second caller is told `503` and
//! `Retry-After`), a deadline per kind (`504`), `?refresh=1` on the hardware
//! at most once every [`REFRESH_INTERVAL`] (a faster one reads the last
//! answer), and every text a backend returns is redacted, stripped of control
//! characters and cut.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderValue, StatusCode, Uri, header};
use axum::response::Response;
use axum::routing::get;
use serde::Serialize;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::backend::{FfmpegProbes, FfmpegSummary, Listing, ProbeError};
use crate::routes::{Fail, Query, Reply, text};
use crate::{ApiState, routes};

/// Most rows an answer carries.
pub const MAX_ROWS: usize = 1000;
/// The least time between two `?refresh=1` that make a probe.
pub const REFRESH_INTERVAL: Duration = Duration::from_secs(10);
/// Longest name, info or url of a row, in characters.
const MAX_FIELD_CHARS: usize = 1024;
/// What a caller refused for a running probe is told to wait, in seconds.
const RETRY_AFTER: u64 = 5;
/// The most the encoder probe may take, under `api.slow_request_timeout_seconds`'s default of 60
/// (it is cancelled with its caller).
const HARDWARE_DEADLINE: Duration = Duration::from_secs(55);
/// The most the device and capability probes may take.
const PROBE_DEADLINE: Duration = Duration::from_secs(30);
/// The most the walk of the media roots may take.
const FILES_DEADLINE: Duration = Duration::from_secs(10);

/// The route that only walks a disk, under the quick deadline.
pub(crate) fn router() -> Router<ApiState> {
    Router::new().route("/api/ffmpeg/files", get(files))
}

/// The three that start FFmpeg, under the slow deadline: a first probe waits
/// for processes (the hardware's takes up to [`HARDWARE_DEADLINE`]).
pub(crate) fn slow() -> Router<ApiState> {
    Router::new()
        .route("/api/ffmpeg", get(summary))
        .route("/api/ffmpeg/devices", get(devices))
        .route("/api/ffmpeg/hardware", get(hardware))
}

/// The bounds of the routes: one probe of each kind at a time and the last
/// refresh.
#[derive(Debug)]
pub(crate) struct Pace {
    devices: Arc<Semaphore>,
    hardware: Arc<Semaphore>,
    files: Arc<Semaphore>,
    summary: Arc<Semaphore>,
    refreshed: Mutex<Option<Instant>>,
}

impl Pace {
    pub(crate) fn new() -> Self {
        let one = || Arc::new(Semaphore::new(1));
        Self { devices: one(), hardware: one(), files: one(), summary: one(), refreshed: Mutex::new(None) }
    }

    /// Whether a `refresh` may start a probe now (and if so, remembers it).
    fn may_refresh(&self, now: Instant) -> bool {
        let mut last = self.refreshed.lock().unwrap_or_else(PoisonError::into_inner);
        if last.is_some_and(|at| now.duration_since(at) < REFRESH_INTERVAL) {
            return false;
        }
        *last = Some(now);
        true
    }
}

fn probes(state: &ApiState) -> Result<Arc<dyn FfmpegProbes>, Fail> {
    state.ffmpeg.clone().ok_or_else(|| text(StatusCode::NOT_IMPLEMENTED, "ffmpeg probes are not enabled"))
}

/// The seat of the one probe of its kind, or `503`.
fn seat(semaphore: &Arc<Semaphore>) -> Result<OwnedSemaphorePermit, Fail> {
    semaphore.clone().try_acquire_owned().map_err(|_| {
        let mut busy = text(StatusCode::SERVICE_UNAVAILABLE, "a probe is running, try again");
        busy.retry_after = Some(RETRY_AFTER);
        busy
    })
}

fn refusal(error: &ProbeError) -> Fail {
    match error {
        ProbeError::Disabled(_) => text(StatusCode::FORBIDDEN, error.to_string()),
        ProbeError::Internal(_) => text(StatusCode::INTERNAL_SERVER_ERROR, clean(&error.to_string(), 256)),
    }
}

/// `raw` redacted, without control characters, cut to `max` characters.
fn clean(raw: &str, max: usize) -> String {
    oxrtc_core::spec::redact(raw).chars().filter(|c| !c.is_control()).take(max).collect()
}

fn json_no_store<T: Serialize>(value: &T) -> Response {
    let mut response = routes::json(value);
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

#[derive(Serialize)]
struct Sources {
    sources: Vec<Listing>,
}

/// go2rtc's `ResponseSources`: the rows as `{"sources": [...]}`, `404` and
/// `no sources` when there are none.
fn sources(rows: Vec<Listing>) -> Reply {
    if rows.is_empty() {
        return Err(text(StatusCode::NOT_FOUND, "no sources"));
    }
    let sources = rows
        .into_iter()
        .take(MAX_ROWS)
        .map(|row| Listing {
            name: clean(&row.name, MAX_FIELD_CHARS),
            info: clean(&row.info, MAX_FIELD_CHARS),
            url: clean(&row.url, MAX_FIELD_CHARS),
        })
        .collect();
    Ok(json_no_store(&Sources { sources }))
}

async fn within<T>(deadline: Duration, work: impl Future<Output = T>) -> Result<T, Fail> {
    tokio::time::timeout(deadline, work).await.map_err(|_| text(StatusCode::GATEWAY_TIMEOUT, "the probe took too long"))
}

/// `GET /api/ffmpeg/devices`.
async fn devices(State(state): State<ApiState>) -> Reply {
    let probes = probes(&state)?;
    let _seat = seat(&state.ffmpeg_pace.devices)?;
    let rows = within(PROBE_DEADLINE, probes.devices()).await?.map_err(|e| refusal(&e))?;
    sources(rows)
}

/// `GET /api/ffmpeg/hardware[?refresh=1]`.
async fn hardware(State(state): State<ApiState>, uri: Uri) -> Reply {
    let probes = probes(&state)?;
    let asked = Query::of(&uri)?.first("refresh").is_some_and(|v| matches!(v, "1" | "true"));
    let _seat = seat(&state.ffmpeg_pace.hardware)?;
    let refresh = asked && state.ffmpeg_pace.may_refresh(Instant::now());
    let rows = within(HARDWARE_DEADLINE, probes.hardware(refresh)).await?.map_err(|e| refusal(&e))?;
    sources(rows)
}

/// `GET /api/ffmpeg/files`.
async fn files(State(state): State<ApiState>) -> Reply {
    let probes = probes(&state)?;
    let _seat = seat(&state.ffmpeg_pace.files)?;
    let rows = within(FILES_DEADLINE, probes.files()).await?.map_err(|e| refusal(&e))?;
    sources(rows)
}

/// `GET /api/ffmpeg`.
async fn summary(State(state): State<ApiState>) -> Reply {
    let probes = probes(&state)?;
    let _seat = seat(&state.ffmpeg_pace.summary)?;
    let summary = within(PROBE_DEADLINE, probes.summary()).await?;
    Ok(json_no_store(&cleaned(summary)))
}

fn cleaned(summary: FfmpegSummary) -> FfmpegSummary {
    let list = |names: Vec<String>| names.into_iter().take(MAX_ROWS).map(|n| clean(&n, 64)).collect();
    FfmpegSummary {
        version: summary.version.map(|v| clean(&v, 128)),
        libavformat: summary.libavformat.map(|v| clean(&v, 32)),
        encoders: list(summary.encoders),
        indevs: list(summary.indevs),
        hardware: clean(&summary.hardware, 32),
        ..summary
    }
}
