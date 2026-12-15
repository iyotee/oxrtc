//! The deadlines of the API and of the RTSP server, and the RTP payload size
//! (P7): the constants of 0.3.0 (the 10 s a request's head and an RTSP message
//! may take, the 10 s and 60 s deadlines of the API's routes, the 75 s a
//! connection may idle, 60 s of RTSP silence, 5 s between `SETUP` and `PLAY`,
//! 1200 bytes of RTP payload) as keys, each bounded, each left out at its
//! default.
//!
//! MediaMTX has `readTimeout` and `writeTimeout` (10 s) for its servers and
//! `rtspSessionTimeout`; go2rtc has none of these keys (a Go HTTP server with
//! no timeouts at all) and `rtsp.pkt_size` for the size of an RTP payload.

use std::time::Duration;

use serde_norway::Value;

use super::{ApiConfig, ConfigError, HlsSection, RtspSection};

/// `api.head_timeout_seconds`: from 1 s to 5 minutes.
pub const MAX_HEAD_TIMEOUT_SECONDS: usize = 300;
/// `api.idle_timeout_seconds`: from 6 s (a connection outlasts the shortest slow deadline, 5 s) to an hour.
pub const MIN_IDLE_TIMEOUT_SECONDS: usize = 6;
/// The longest idle time.
pub const MAX_IDLE_TIMEOUT_SECONDS: usize = 3600;
/// `api.request_timeout_seconds`: from 1 s to 5 minutes.
pub const MAX_REQUEST_TIMEOUT_SECONDS: usize = 300;
/// `api.slow_request_timeout_seconds`: from 5 s to 10 minutes.
pub const MIN_SLOW_TIMEOUT_SECONDS: usize = 5;
/// The longest deadline of a slow route.
pub const MAX_SLOW_TIMEOUT_SECONDS: usize = 600;
/// The longest RTSP message, session and setup deadlines: an hour.
pub const MAX_RTSP_TIMEOUT_SECONDS: usize = 3600;

/// The API's deadlines, in seconds; `None` is the server's default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ApiTimeouts {
    /// `api.head_timeout_seconds`: a request's head must arrive within this
    /// long of its first byte (10).
    pub head: Option<usize>,
    /// `api.idle_timeout_seconds`: a connection that neither reads nor writes
    /// for this long is closed (75).
    pub idle: Option<usize>,
    /// `api.request_timeout_seconds`: the deadline of most requests (10).
    pub request: Option<usize>,
    /// `api.slow_request_timeout_seconds`: the deadline of the routes that
    /// wait for a source (60).
    pub slow: Option<usize>,
}

/// Seconds from `min` to `max`, or `None` for an empty value.
pub(super) fn ranged(value: &Value, path: &str, min: usize, max: usize) -> Result<Option<usize>, ConfigError> {
    let bad = || ConfigError::Invalid(format!("{path}: expected a whole number from {min} to {max}"));
    match value {
        Value::Null => Ok(None),
        Value::Number(n) => n
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .filter(|n| (min..=max).contains(n))
            .map(Some)
            .ok_or_else(bad),
        _ => Err(bad()),
    }
}

/// Reads `api.<key>` when it is one of the deadlines; whether it was.
pub(super) fn api_key(timeouts: &mut ApiTimeouts, key: &str, value: &Value, path: &str) -> Result<bool, ConfigError> {
    match key {
        "head_timeout_seconds" => timeouts.head = ranged(value, path, 1, MAX_HEAD_TIMEOUT_SECONDS)?,
        "idle_timeout_seconds" => {
            timeouts.idle = ranged(value, path, MIN_IDLE_TIMEOUT_SECONDS, MAX_IDLE_TIMEOUT_SECONDS)?;
        }
        "request_timeout_seconds" => timeouts.request = ranged(value, path, 1, MAX_REQUEST_TIMEOUT_SECONDS)?,
        "slow_request_timeout_seconds" => {
            timeouts.slow = ranged(value, path, MIN_SLOW_TIMEOUT_SECONDS, MAX_SLOW_TIMEOUT_SECONDS)?;
        }
        _ => return Ok(false),
    }
    Ok(true)
}

/// Reads `rtsp.<key>` when it is a deadline or the payload size; whether it was.
pub(super) fn rtsp_key(rtsp: &mut RtspSection, key: &str, value: &Value, path: &str) -> Result<bool, ConfigError> {
    match key {
        "request_timeout_seconds" => rtsp.request_timeout_seconds = ranged(value, path, 1, MAX_RTSP_TIMEOUT_SECONDS)?,
        "session_timeout_seconds" => rtsp.session_timeout_seconds = ranged(value, path, 1, MAX_RTSP_TIMEOUT_SECONDS)?,
        "setup_play_timeout_seconds" => {
            rtsp.setup_play_timeout_seconds = ranged(value, path, 1, MAX_RTSP_TIMEOUT_SECONDS)?;
        }
        "udp_max_payload" => {
            rtsp.udp_max_payload = ranged(value, path, MIN_UDP_MAX_PAYLOAD, MAX_UDP_MAX_PAYLOAD)?;
        }
        "udp_buffer_kib" => {
            rtsp.udp_buffer_kib = ranged(value, path, 0, MAX_UDP_BUFFER_KIB)?;
        }
        "pkt_size" => {
            rtsp.pkt_size = ranged(value, path, MIN_PKT_SIZE, MAX_PKT_SIZE)?;
        }
        _ => return Ok(false),
    }
    Ok(true)
}

/// The RTP payload bounds of `rtsp.pkt_size`: the RTSP server's own (held
/// together by the binary's tests).
pub const MIN_PKT_SIZE: usize = 188;
/// The bounds of `rtsp.udp_max_payload` (the largest datagram sent over UDP:
/// 1500 less the IP and UDP headers) and of `rtsp.udp_buffer_kib`, also held
/// to the RTSP server's by the binary's tests.
pub const MIN_UDP_MAX_PAYLOAD: usize = 200;
/// The largest `rtsp.udp_max_payload`.
pub const MAX_UDP_MAX_PAYLOAD: usize = 1472;
/// The largest `rtsp.udp_buffer_kib`.
pub const MAX_UDP_BUFFER_KIB: usize = 16 * 1024;
/// The largest `rtsp.pkt_size`.
pub const MAX_PKT_SIZE: usize = 1460;

impl ApiTimeouts {
    /// The deadline of most requests.
    pub fn request(&self) -> Duration {
        seconds(self.request, crate::routes::QUICK_TIMEOUT)
    }

    /// The deadline of the routes that wait for a source.
    pub fn slow(&self) -> Duration {
        seconds(self.slow, crate::routes::SLOW_TIMEOUT)
    }

    /// How long a connection may idle.
    pub fn idle(&self) -> Duration {
        seconds(self.idle, crate::listener::IDLE_TIMEOUT)
    }

    /// How long a request's head may take.
    pub fn head(&self) -> Duration {
        seconds(self.head, crate::listener::HEAD_TIMEOUT)
    }

    /// The listener's bounds with these deadlines over its defaults.
    pub fn serve_limits(&self, defaults: crate::ServeLimits) -> crate::ServeLimits {
        crate::ServeLimits { idle_timeout: self.idle(), head_timeout: self.head(), ..defaults }
    }
}

fn seconds(value: Option<usize>, default: Duration) -> Duration {
    value.map_or(default, |s| Duration::from_secs(u64::try_from(s).unwrap_or(u64::MAX)))
}

/// The deadlines against one another, and against the HLS wait: a connection
/// must outlast the slowest request it carries, a slow route must outlast a
/// quick one and the longest wait of a blocking playlist reload.
pub(super) fn check(api: &ApiConfig, hls: &HlsSection) -> Result<(), ConfigError> {
    let t = &api.timeouts;
    let (request, slow, idle) = (t.request(), t.slow(), t.idle());
    let invalid = |what: String| Err(ConfigError::Invalid(what));
    if slow < request {
        return invalid(format!(
            "api.slow_request_timeout_seconds ({}) is shorter than api.request_timeout_seconds ({})",
            slow.as_secs(),
            request.as_secs()
        ));
    }
    if idle <= slow {
        return invalid(format!(
            "api.idle_timeout_seconds ({}) must be longer than api.slow_request_timeout_seconds ({}): \
             a connection waiting for its answer would be closed",
            idle.as_secs(),
            slow.as_secs()
        ));
    }
    let wait = hls.limits().max_wait;
    if wait >= slow {
        return invalid(format!(
            "hls.max_wait_seconds ({}) must be shorter than api.slow_request_timeout_seconds ({}): \
             a blocking playlist reload would be cut",
            wait.as_secs(),
            slow.as_secs()
        ));
    }
    Ok(())
}
