//! Camera ingest for oxrtc: `rtsp://`, `rtsps://` and `rtspx://` sources, on
//! top of [retina](https://crates.io/crates/retina).
//!
//! [`RtspFactory`] registers for the three schemes (`rtspx` is go2rtc's name
//! for TLS that is never checked). A source is one of two things,
//! decided by [`SourceFactory::build`] without any I/O:
//!
//! - **Our own relay**: `rtsp://127.0.0.1:<port>/<name>?<query>` (also
//!   `localhost` and `[::1]`) whose port is one of
//!   [`RtspClientConfig::loopback_ports`]. That is how go2rtc configurations
//!   spell "another stream of this server"; it becomes the core's alias
//!   ([`LocalDriver`](oxrtc_core::local::LocalDriver)): its consumers read that
//!   stream's own source, with no network hop, no copy and no supervisor of
//!   its own. Its `#timeout=N` is accepted and has no effect (the stream it
//!   names has its own).
//! - **A camera**: DESCRIBE, SETUP over TCP interleaved (video first, then
//!   audio), PLAY, then every access unit is published into the core. H.264 and
//!   H.265 frames are length-prefixed NAL units (retina's own output), with the
//!   parameter sets repeated before each keyframe. `#timeout=N` sets the stall
//!   timeout of the source, in seconds; `#media=` sets up only the kinds it
//!   names; `#transport=` names how the media is carried (only `tcp` is done:
//!   the others are refused as [`SpecError::Unsupported`] naming the step that
//!   brings them). The camera's speaker (ONVIF's backchannel) is the source's `talker`
//!   (`talk.rs`, F12A3), a session of its own; `#backchannel=0` never asks for it. While it
//!   plays the driver says where it is connected and counts its packets
//!   ([`SourceDriver::detail`]).
//!
//! Credentials come from the URL's user information; retina receives them
//! separately and the URL without them. Logs name a source only in its
//! redacted form.
//!
//! retina logs through the `log` crate under the `retina` target, and some of
//! its warnings are routine with cheap cameras: the binary's log bridge is
//! expected to demote that target's warnings to debug (see [`RETINA_LOG_TARGET`]).
#![forbid(unsafe_code)]

mod auto;
mod codec;
mod codec_table;
mod driver;
/// Harness of the fuzz target `source_spec` (`fuzz/`) and its property tests.
#[cfg(any(test, feature = "fuzzing"))]
#[doc(hidden)]
pub mod fuzzing;
mod options;
mod stale;
mod talk;
mod talk_gate;
mod talk_options;
mod talk_session;
mod target;
mod tls;
mod transport;
mod tunnel;

use std::sync::Arc;
use std::time::Duration;

use oxrtc_core::local::LocalDriver;
use oxrtc_core::{FactoryCtx, SourceDriver, SourceFactory, SourceSpec, SpecError};
use oxrtc_net::Tls;

pub use codec_table::carries;
pub use driver::MAX_RTSP_MESSAGE_BYTES;
pub use options::{ClientTransport, UdpSettings};
pub use oxrtc_core::spec::MAX_TIMEOUT_SECS;
pub use stale::{MAX_STALE_WAIT, SILENT_STALE_WAIT};
pub use target::{DEFAULT_RTSP_PORT, DEFAULT_RTSPS_PORT};

use crate::driver::RtspDriver;
use crate::target::{Defaults, Target};

/// The `log` target retina writes under.
pub const RETINA_LOG_TARGET: &str = "retina";

/// How the RTSP client behaves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RtspClientConfig {
    /// Ports of our own RTSP server: a loopback URL on one of them is read
    /// in-process. Defaults to go2rtc's default `rtsp.listen` port, 8554; the
    /// binary sets the port it actually listens on.
    pub loopback_ports: Vec<u16>,
    /// Stall timeout of a camera whose source has no `#timeout=N`.
    pub default_stall_timeout: Duration,
    /// `User-Agent` sent to cameras.
    pub user_agent: String,
    /// Certificates (DER) an `rtsps` camera's may chain to, besides the
    /// operating system's, for a source that says `#verify`: a private
    /// authority.
    pub extra_roots: Vec<Vec<u8>>,
    /// How a source with no `#transport=` is read (the file's
    /// `rtsp.client.transport`): `tcp`, go2rtc's, and what the owner's cameras need.
    pub transport: ClientTransport,
    /// The ports, receive buffer and reorder window of a source read over
    /// UDP (the file's `rtsp.client.udp_*`).
    pub udp: UdpSettings,
    /// The local address a camera is connected from, when the host has
    /// several (`rtsp.client.bind`).
    pub bind: Option<std::net::IpAddr>,
}

impl Default for RtspClientConfig {
    fn default() -> Self {
        Self {
            loopback_ports: vec![8554],
            default_stall_timeout: Duration::from_secs(15),
            user_agent: concat!("oxrtc/", env!("CARGO_PKG_VERSION")).to_owned(),
            extra_roots: Vec::new(),
            transport: ClientTransport::Tcp,
            udp: UdpSettings::default(),
            bind: None,
        }
    }
}

/// Builds drivers for `rtsp://` and `rtsps://` sources.
#[derive(Debug, Clone)]
pub struct RtspFactory {
    config: RtspClientConfig,
    tls: Arc<Tls>,
}

impl RtspFactory {
    /// A factory with this configuration. A `default_stall_timeout` outside
    /// the range `#timeout=N` accepts (1 s to [`MAX_TIMEOUT_SECS`]) is clamped
    /// into it, and a `user_agent` that is not a valid header value (control or
    /// non-ASCII characters, which retina would panic on) is replaced by the
    /// default one.
    pub fn new(mut config: RtspClientConfig) -> Self {
        config.default_stall_timeout =
            config.default_stall_timeout.clamp(Duration::from_secs(1), Duration::from_secs(MAX_TIMEOUT_SECS));
        let (low, high) = config.udp.ports;
        if low < 1024 || high <= low {
            tracing::warn!("invalid UDP port range in the configuration; using the default one");
            config.udp.ports = UdpSettings::default().ports;
        }
        if !is_header_value(&config.user_agent) {
            tracing::warn!("invalid RTSP user agent in the configuration; using the default one");
            config.user_agent = RtspClientConfig::default().user_agent;
        }
        let tls = Arc::new(Tls::new(std::mem::take(&mut config.extra_roots)));
        Self { config, tls }
    }
}

/// Whether retina accepts `value` as a header value: printable ASCII, inner
/// spaces and tabs allowed. Empty is accepted too (retina then sends its own).
fn is_header_value(value: &str) -> bool {
    let bytes = value.as_bytes();
    let edge = |b: Option<&u8>| b.is_none_or(|b| matches!(b, 0x21..=0x7E));
    edge(bytes.first()) && edge(bytes.last()) && bytes.iter().all(|b| matches!(b, 0x20..=0x7E | b'\t'))
}

impl SourceFactory for RtspFactory {
    fn schemes(&self) -> &[&'static str] {
        &["rtsp", "rtsps", "rtspx", "rtsp+ws", "rtsps+ws", "rtsp+http", "rtsps+http"]
    }

    fn build(&self, spec: &SourceSpec, ctx: &FactoryCtx) -> Result<Arc<dyn SourceDriver>, SpecError> {
        let defaults = Defaults {
            stall_timeout: self.config.default_stall_timeout,
            transport: self.config.transport,
            udp: self.config.udp,
            bind: self.config.bind,
        };
        match target::parse(spec, &self.config.loopback_ports, defaults)? {
            Target::Loopback { name, query } => LocalDriver::build(ctx.stream_name(), &name, &query),
            Target::Camera(camera) => Ok(Arc::new(RtspDriver::new(
                *camera,
                spec.redacted(),
                self.config.user_agent.clone(),
                self.tls.clone(),
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bad_user_agent_falls_back_to_the_default() {
        let default = RtspClientConfig::default().user_agent;
        for bad in ["evil\r\nX-Injected: 1", "caf\u{e9}", " padded", "tab\t", "nul\0"] {
            let factory = RtspFactory::new(RtspClientConfig { user_agent: bad.into(), ..RtspClientConfig::default() });
            assert_eq!(factory.config.user_agent, default, "{bad:?}");
        }
        for good in ["NVR/1.0 (x86_64)", "a", ""] {
            let factory = RtspFactory::new(RtspClientConfig { user_agent: good.into(), ..RtspClientConfig::default() });
            assert_eq!(factory.config.user_agent, good);
        }
    }

    #[test]
    fn the_default_stall_timeout_is_clamped() {
        for (given, kept) in [(Duration::ZERO, 1), (Duration::MAX, MAX_TIMEOUT_SECS), (Duration::from_secs(20), 20)] {
            let factory =
                RtspFactory::new(RtspClientConfig { default_stall_timeout: given, ..RtspClientConfig::default() });
            assert_eq!(factory.config.default_stall_timeout, Duration::from_secs(kept));
        }
    }
}
