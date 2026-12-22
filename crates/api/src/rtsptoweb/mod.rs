//! The RTSPtoWeb API on this server's own routes (HASSHM1, D125).
//!
//! RTSPtoWeb is the server Home Assistant's older `rtsp_to_webrtc`
//! integration and its client library speak to; go2rtc 1.9.15 imitates a
//! slice of it (`/static`, `/streams`, `/stream/<id>/add`, every other path
//! under `/stream/` read as an offer). Here the routes are real: a stream is
//! made, listed, changed, reloaded and deleted, a WebRTC offer is answered,
//! all under the API's authentication, its cross-site rule, its body and time
//! limits and `api.allow_stream_changes`. The shim owns the streams it made
//! (a bounded registry, removed when idle) and refuses an id that names a
//! stream it did not make instead of replacing it ([`registry`]).

mod answers;
mod batch;
pub(crate) mod forms;
mod offer;
mod playback;
mod registry;
mod routes;

use std::sync::Arc;
use std::time::Duration;

pub(crate) use routes::{quick, slow};

/// Streams the shim may hold at once (`api.rtsp_to_web_max`).
pub const DEFAULT_MAX_STREAMS: usize = 16;
/// How long a stream of the shim's is kept with no viewer
/// (`api.rtsp_to_web_idle_s`), in seconds.
pub const DEFAULT_IDLE_SECS: u64 = 120;
/// The most `api.rtsp_to_web_max` may say.
pub const MAX_STREAMS_LIMIT: usize = 1024;
/// The most `api.rtsp_to_web_idle_s` may say, in seconds: a day.
pub const MAX_IDLE_SECS: usize = 86_400;

/// `api.rtsp_to_web`, `rtsp_to_web_max` and `rtsp_to_web_idle_s`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RtspToWebSettings {
    /// Whether the routes answer (go2rtc's are always there).
    pub enabled: bool,
    /// Streams the shim may hold at once.
    pub max_streams: usize,
    /// How long one is kept after its last viewer.
    pub idle: Duration,
}

impl Default for RtspToWebSettings {
    fn default() -> Self {
        Self { enabled: true, max_streams: DEFAULT_MAX_STREAMS, idle: Duration::from_secs(DEFAULT_IDLE_SECS) }
    }
}

/// The shim's settings and the streams it made.
#[derive(Default)]
pub(crate) struct Shim {
    pub(crate) settings: RtspToWebSettings,
    pub(crate) registry: Arc<registry::Registry>,
}

impl Shim {
    pub(crate) fn new(settings: RtspToWebSettings) -> Self {
        Self { settings, registry: Arc::default() }
    }
}
