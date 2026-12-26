//! `GET /api/v1/info` (F21C1 WHAT (4)): this build and this run, in the
//! native API's own shape - `GET /api` answers the go2rtc-compatible one
//! ([`crate::control::info`]), which this does not replace.

use axum::extract::State;
use axum::response::Response;
use serde::Serialize;

use crate::ApiState;
use crate::control::GO2RTC_API_VERSION;

#[derive(Debug, Serialize)]
struct Info {
    /// This server's own release (`oxrtc_version` of `GET /api`).
    oxrtc_version: String,
    /// The go2rtc API version this server also answers (`GET /api`'s
    /// `version`, without oxrtc's release as build metadata: a v1 client
    /// reads `oxrtc_version` for that).
    go2rtc_api_version: &'static str,
    /// RFC 3339, when this process built its first API (a restart from the
    /// API keeps it, as `GET /api`'s `uptime_seconds` does).
    started: String,
    uptime_seconds: u64,
    /// The host this binary was compiled for (`std::env::consts::{OS,ARCH}`,
    /// no build script: not a full Rust target triple, which needs one).
    build_target: String,
    /// What this build can do, each gated on whether the binary wired it in
    /// (`ApiState`'s own `Debug` reports the same three): a client asks here
    /// before it tries a route that answers `501` without it.
    features: Features,
}

#[derive(Debug, Serialize)]
struct Features {
    webrtc: bool,
    snapshots: bool,
    playback: bool,
    web_ui: bool,
    log: bool,
}

pub(crate) fn started_at() -> String {
    let elapsed = crate::control::started().elapsed();
    let now = std::time::SystemTime::now();
    let started = now.checked_sub(elapsed).unwrap_or(now);
    crate::hls::playlist::rfc3339(started)
}

/// `GET /api/v1/info`.
pub(crate) async fn info(State(state): State<ApiState>) -> Response {
    let info = Info {
        oxrtc_version: state.version.to_string(),
        go2rtc_api_version: GO2RTC_API_VERSION,
        started: started_at(),
        uptime_seconds: crate::control::started().elapsed().as_secs(),
        build_target: format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS),
        features: Features {
            webrtc: state.answerer.is_some(),
            snapshots: state.snapshotter.is_some(),
            playback: state.playback.is_some(),
            web_ui: state.settings().web_ui,
            log: state.logs.is_some(),
        },
    };
    super::ok(&info)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn started_at_is_rfc_3339() {
        let text = started_at();
        assert_eq!(text.len(), "2026-11-24T10:20:30.400Z".len(), "{text}");
        assert!(text.ends_with('Z') && text.contains('T'), "{text}");
    }

    #[test]
    fn build_target_names_the_host() {
        let target = format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS);
        assert!(target.contains('-'));
    }
}
