//! `POST /api/stream.ts?dst=<stream>` and `POST /api/stream?dst=<stream>`
//! (F14 TSOUT3, D218), go2rtc's HTTP ingest: a sender (FFmpeg's `-f mpegts`
//! over HTTP, a script) writes media in the request body and the stream is fed
//! by it until the body ends.
//!
//! go2rtc reads the body with `mpegts.Open` (`stream.ts`) or `magic.Open` (any
//! sniffed format) and *adds* the sender to the stream's producers, whoever
//! the sender is. oxrtc takes the stream through the core's ingest registry
//! ([`oxrtc_core::Ingest`], the one RTSP `ANNOUNCE` and WHIP use): one
//! publisher a stream, a newcomer replaces it (MediaMTX's
//! `overridePublisher`), and the bounds are the registry's plus the routes' own
//! (`api.max_ingests`, `api.max_ingests_per_ip`, `api.ingest_max_mbit`). The
//! bytes go through the raw-format pump ([`oxrtc_rawfmt::Pump`]) with the
//! transport-stream reader, so a consumer sees tracks and frames as from a
//! camera. MediaMTX has no HTTP ingest.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use oxrtc_core::{CancellationToken, CloseReason, Ingest, PublishRefusal, PublishRequest, SourceError};
use oxrtc_rawfmt::{Format, Pump, PumpSpec, Registry};
use oxrtc_rawnet::{TsReader, TsStats};

use crate::ingest_io::{self, Body, Paced};
use crate::routes::{Fail, Query, Reply, text};
use crate::slots::Slots;
use crate::streams::forbidden;
use crate::ws::Shutdown;
use crate::{ApiState, config::IngestSettings};

/// The protocol's name in the ingest registry's policies and in the
/// publishers' listing.
pub const PROTOCOL: &str = "http";

/// How long a pushed stream may go without a frame.
const STALL: Duration = Duration::from_secs(15);

/// What the ingest routes hold: the registry, and the routes' bounds.
#[derive(Clone)]
pub(crate) struct Ingests {
    registry: Arc<Ingest>,
    slots: Arc<Slots>,
    bytes_per_second: u64,
}

impl Ingests {
    pub(crate) fn new(registry: Arc<Ingest>, settings: &IngestSettings) -> Self {
        Self {
            registry,
            slots: Arc::new(Slots::new("http ingest", settings.total(), settings.per_ip())),
            bytes_per_second: settings.max_bytes_per_second(),
        }
    }
}

/// `POST /api/stream.ts`: the body is an MPEG-TS, whatever its first bytes say.
pub(crate) async fn post_ts(State(state): State<ApiState>, request: Request) -> Reply {
    push(state, request, Some(Format::MpegTs { stride: 188 }), "stream.ts").await
}

/// `POST /api/stream`: the body is any format this build reads, told from its
/// first bytes.
pub(crate) async fn post_any(State(state): State<ApiState>, request: Request) -> Reply {
    push(state, request, None, "stream").await
}

/// What a refused publication is told as.
pub(crate) fn refused(refusal: &PublishRefusal) -> Fail {
    let status = match refusal {
        PublishRefusal::Disabled | PublishRefusal::NeedCredentials | PublishRefusal::BadCredentials => {
            StatusCode::FORBIDDEN
        }
        PublishRefusal::Forbidden => StatusCode::FORBIDDEN,
        PublishRefusal::BadName(_) => StatusCode::BAD_REQUEST,
        PublishRefusal::NoSuchStream => StatusCode::NOT_FOUND,
        PublishRefusal::AlreadyPublishing => StatusCode::CONFLICT,
        PublishRefusal::TooManyPublishers
        | PublishRefusal::TooManyFromAddress
        | PublishRefusal::TooManyStreams
        | PublishRefusal::TooManySources
        | PublishRefusal::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
    };
    let message = match refusal {
        PublishRefusal::NoSuchStream => "stream not found".to_owned(),
        other => other.to_string(),
    };
    text(status, message)
}

/// What the end of the pump is told to the sender, when there is still a
/// sender to tell: the end of the body is `200`, the rest says why not.
fn outcome(result: &Result<(), SourceError>, what: &str, stream: &str) -> Reply {
    let (status, reason) = match result {
        Ok(()) | Err(SourceError::Ended) => return Ok(StatusCode::OK.into_response()),
        Err(SourceError::Protocol(reason)) => (StatusCode::BAD_REQUEST, reason.clone()),
        Err(SourceError::Unsupported(reason)) => (StatusCode::UNSUPPORTED_MEDIA_TYPE, reason.clone()),
        Err(SourceError::Stalled) => (StatusCode::REQUEST_TIMEOUT, "the sender stopped writing media".to_owned()),
        Err(other) => (StatusCode::BAD_REQUEST, other.to_string()),
    };
    tracing::info!(stream, route = what, status = status.as_u16(), "api: ingest ended: {reason}");
    Err(text(status, reason))
}

async fn push(state: ApiState, request: Request, format: Option<Format>, what: &'static str) -> Reply {
    if !state.settings().permissions.ingest {
        return Err(forbidden("allow_ingest"));
    }
    let Some(ingests) = state.ingests.clone() else {
        return Err(text(StatusCode::NOT_IMPLEMENTED, "no ingest on this server"));
    };
    let query = Query::of(request.uri())?;
    let name = query.first("dst").unwrap_or_default().to_owned();
    if name.is_empty() {
        // go2rtc's answer to a `dst` that names nothing.
        return Err(text(StatusCode::NOT_FOUND, "stream not found"));
    }
    let remote = crate::mp4::remote(request.extensions());
    let shutdown = request.extensions().get::<Shutdown>().map_or_else(CancellationToken::new, |s| s.0.clone());
    // The sender's address as the registry counts it; a Unix socket's has none.
    let peer = remote.unwrap_or_else(|| SocketAddr::from(([127, 0, 0, 1], 0)));
    let slot = ingests
        .slots
        .try_open(remote)
        .ok_or_else(|| text(StatusCode::SERVICE_UNAVAILABLE, "too many ingests (api.max_ingests)"))?;
    let lease = ingests
        .registry
        .open(&PublishRequest { protocol: PROTOCOL, path: &name, peer, credentials: None })
        .map_err(|refusal| refused(&refusal))?;
    tracing::info!(stream = %name, route = what, remote = %peer, "api: ingest started");
    let body: Body = Paced::new(request.into_body().into_data_stream(), ingests.bytes_per_second, ingest_io::IDLE);
    let spec = PumpSpec { format, stall: STALL, ..PumpSpec::default() };
    let pump = Pump::new(Arc::new(readers()));
    let cancel = CancellationToken::new();
    let result = tokio::select! {
        result = pump.run(body, spec, lease.sink(), cancel.clone()) => result,
        () = shutdown.cancelled() => Ok(()),
        reason = lease.closed() => {
            tracing::info!(stream = %name, route = what, %reason, "api: ingest replaced");
            return Err(text(replaced_status(reason), reason.to_string()));
        }
    };
    cancel.cancel();
    drop(lease);
    drop(slot);
    outcome(&result, what, &name)
}

fn replaced_status(reason: CloseReason) -> StatusCode {
    match reason {
        CloseReason::Overridden => StatusCode::CONFLICT,
        CloseReason::Kicked | CloseReason::Removed => StatusCode::GONE,
    }
}

/// The readers an ingest's pump builds: the bitstreams of the raw-format
/// crate and, for MPEG-TS, the transport-stream source.
fn readers() -> Registry {
    let mut registry = Registry::builtin();
    let stats = Arc::new(TsStats::default());
    let factory = TsReader::factory("http ingest".to_owned(), None, oxrtc_rawnet::udp_spec::DEFAULT_PROBE_MS, stats);
    registry.register(Format::MpegTs { stride: 188 }.family(), factory);
    registry
}

#[cfg(test)]
#[path = "ingest_tests.rs"]
mod tests;
