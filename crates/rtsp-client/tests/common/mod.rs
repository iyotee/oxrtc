//! Helpers shared by the integration tests.
#![allow(dead_code, missing_docs, clippy::unwrap_used, clippy::panic, clippy::indexing_slicing)]

pub mod auto_camera;
pub mod camera;
pub mod front;
pub mod peers;
pub mod real;
pub mod speaker;
pub mod speaker_camera;
pub mod tls;
pub mod udp_camera;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use oxrtc_core::{Drivers, Hub, Limits, SourceState, Stream};
use oxrtc_rtsp_client::{RtspClientConfig, RtspFactory};

#[path = "../../../net/tests/ports/mod.rs"]
mod ports;
#[allow(unused_imports)]
pub use ports::free_port;

/// Says why a test skips itself (a program it needs is not on this machine),
/// and fails it instead where `OXRTC_NO_SKIP` is set, as CI sets it.
pub fn skip(why: &str) {
    assert!(std::env::var_os("OXRTC_NO_SKIP").is_none(), "{why}: a skip is a failure where OXRTC_NO_SKIP is set");
    eprintln!("SKIP: {why}");
}

/// The `name` program `PATH` holds, else the bare name, which is no file: the
/// caller says what is missing.
pub fn on_path(name: &str) -> PathBuf {
    let exe = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).map(|dir| dir.join(&exe)).find(|p| p.is_file()).unwrap_or_else(|| exe.into())
}

/// A hub with the RTSP factory, quick retries and a short idle grace.
pub fn hub(loopback_ports: Vec<u16>) -> Arc<Hub> {
    hub_with(RtspClientConfig { loopback_ports, ..RtspClientConfig::default() })
}

/// The same hub, with this client configuration.
pub fn hub_with(config: RtspClientConfig) -> Arc<Hub> {
    hub_built(config, limits())
}

/// The same hub, taking no frame over `max_frame_bytes`.
pub fn hub_capped(max_frame_bytes: usize) -> Arc<Hub> {
    hub_built(RtspClientConfig::default(), Limits { max_frame_bytes, ..limits() })
}

fn limits() -> Limits {
    Limits {
        probe_timeout: Duration::from_secs(20),
        connect_timeout: Duration::from_secs(20),
        stall_timeout: Duration::from_secs(20),
        idle_grace: Duration::from_millis(100),
        backoff_initial: Duration::from_millis(200),
        backoff_max: Duration::from_secs(1),
        ..Limits::default()
    }
}

fn hub_built(config: RtspClientConfig, limits: Limits) -> Arc<Hub> {
    let mut drivers = Drivers::new();
    drivers.register(Arc::new(RtspFactory::new(config)));
    Hub::new(drivers, limits)
}

/// Polls the state of the stream's first source until `pred` holds.
pub async fn wait_state(stream: &Arc<Stream>, within: Duration, pred: impl Fn(&SourceState) -> bool) -> SourceState {
    let deadline = tokio::time::Instant::now() + within;
    loop {
        let state = stream.snapshot().sources[0].state.clone();
        if pred(&state) {
            return state;
        }
        assert!(tokio::time::Instant::now() < deadline, "state still {state:?} after {within:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Waits until the first source is retrying, and returns its error text.
pub async fn retry_error(stream: &Arc<Stream>, within: Duration) -> String {
    match wait_state(stream, within, |s| matches!(s, SourceState::Retrying { .. })).await {
        SourceState::Retrying { error, .. } => error,
        other => panic!("not retrying: {other:?}"),
    }
}
