//! Sources that listen: an encoder pushes media at a port of this server and
//! the stream carries it. `rtp://` and `udp+rtp://` (RTP over UDP and
//! multicast, described by an SDP or a shorthand) and `udp://` and
//! `udp+mpegts://` (MPEG-TS over UDP and multicast) are here; MPEG-TS pushed
//! over TCP and Unix sockets follows in this crate (RAWNET4, RAWNET5).
//!
//! The socket layer is `oxrtc-net` (`UdpListener`, `ListenerRegistry`); the
//! RTP depacketizers are `oxrtc-depacketize`'s, the one RTP path of the
//! program. This crate keeps the receiving rules: header validation, a bounded
//! reorder window, the sender lock and the packets-a-second ceiling
//! ([`receiver`]), and the description of the media ([`sdp`], [`spec`]).

mod codec_table;
#[cfg(any(test, feature = "fuzzing"))]
#[doc(hidden)]
pub mod fuzzing;
#[cfg(test)]
mod fuzzing_tests;
#[cfg(any(test, feature = "fuzzing"))]
mod fuzzing_udp;
mod queue;
pub mod receiver;
pub mod sdp;
pub mod sender;
mod source;
pub mod spec;
mod ts_reader;
mod udp_source;
pub mod udp_spec;

use std::sync::Arc;

use oxrtc_core::{FactoryCtx, SourceDriver, SourceFactory, SourceSpec, SpecError};
use oxrtc_net::ListenerRegistry;

pub use codec_table::carries;
pub use source::RtpDriver;
pub use ts_reader::{TsReader, TsSnapshot, TsStats};
pub use udp_source::UdpDriver;

/// The schemes of the RTP listening source: MediaMTX's `udp+rtp://` and the
/// short `rtp://`.
pub const SCHEMES: [&str; 2] = ["rtp", "udp+rtp"];

/// Every scheme this crate listens for: RTP, and MPEG-TS pushed over UDP
/// (MediaMTX's `udp://` and `udp+mpegts://`).
const ALL_SCHEMES: [&str; 4] = ["rtp", "udp+rtp", "udp", "udp+mpegts"];

/// Builds the listening sources.
#[derive(Debug, Clone)]
pub struct RawnetFactory {
    registry: ListenerRegistry,
    rcvbuf_kib: usize,
}

impl RawnetFactory {
    /// A factory whose sources take their sockets from `registry` and ask the
    /// system for `rcvbuf_kib` of receive buffer unless a source says otherwise
    /// (`sources.max_listeners`, `sources.udp_read_buffer_kib`).
    pub fn new(registry: ListenerRegistry, rcvbuf_kib: usize) -> Self {
        Self { registry, rcvbuf_kib }
    }
}

impl SourceFactory for RawnetFactory {
    fn schemes(&self) -> &[&'static str] {
        &ALL_SCHEMES
    }

    fn build(&self, spec: &SourceSpec, _ctx: &FactoryCtx) -> Result<Arc<dyn SourceDriver>, SpecError> {
        if udp_spec::UDP_SCHEMES.contains(&spec.scheme()) {
            let plan = udp_spec::UdpPlan::parse(spec, self.rcvbuf_kib)?;
            return Ok(Arc::new(UdpDriver::new(spec.redacted(), plan, self.registry.clone())));
        }
        let plan = spec::RtpPlan::parse(spec, self.rcvbuf_kib)?;
        Ok(Arc::new(RtpDriver::new(spec.redacted(), plan, self.registry.clone())))
    }
}
