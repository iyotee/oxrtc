//! WebRTC as a **source** (F29 WH1): the schemes `webrtc:` (go2rtc),
//! `whep://` and `wheps://` (MediaMTX), read as a [`PullDriver`] that pulls a
//! stream from a WebRTC peer into the hub.
//!
//! Three layers, none of which knows the others' insides:
//!
//! - the media engine, [`oxrtc_core::PeerConnector`] (one `str0m` session on
//!   its own socket, `crates/webrtc/src/client`);
//! - the **dialects** ([`dialect`]): how the offer and the answer of one kind
//!   of peer travel (WHEP, go2rtc's WebSocket, a vendor's cloud), registered by
//!   key so each lives in its own file;
//! - the driver ([`driver`]): one run is one session, supervised, listed and
//!   closed like any other source of the hub.
//!
//! [`PullFactory`] is the one thing the binary registers.

pub mod creality;
pub mod creality_wire;
mod defaults;
mod detail;
pub mod dialect;
pub mod driver;
pub mod go2rtc_ws;
#[cfg(test)]
mod go2rtc_ws_fake;
mod go2rtc_ws_session;
mod http;
pub mod ice;
pub mod kinesis;
pub mod link;
pub mod milestone;
mod milestone_api;
mod milestone_session;
pub mod milestone_wire;
pub mod signal;
pub mod spec;
#[cfg(test)]
pub(crate) mod testing;
pub mod whep;
#[cfg(test)]
mod whep_fake;
pub mod whep_wire;
pub mod ws_exchange;

use std::sync::Arc;

use oxrtc_core::{FactoryCtx, PeerConfig, PeerConnector, SourceDriver, SourceFactory, SourceSpec, SpecError};

pub use creality::Creality;
pub use defaults::PullDefaults;
pub use dialect::{
    CLOSE_BOUND, Dialect, DialectKey, DialectRegistry, DialectRequest, DialectSession, Pending, Signalled, Signalling,
};
pub use driver::PullDriver;
pub use go2rtc_ws::Go2rtcWs;
pub use milestone::Milestone;
pub use spec::{Admission, COMMON_FRAGMENTS, PullOptions, Trickle};
pub use whep::Whep;

/// The schemes of a pulled source.
pub const SCHEMES: [&str; 3] = ["webrtc", "whep", "wheps"];

/// Builds a [`PullDriver`] for each source of the three schemes.
pub struct PullFactory {
    connector: Arc<dyn PeerConnector>,
    dialects: DialectRegistry,
    defaults: PullDefaults,
}

impl PullFactory {
    /// A factory whose sessions are opened on `connector`, with the dialects
    /// this build has ([`DialectRegistry::standard`]) and no defaults of the
    /// session beyond the contract's own.
    pub fn new(connector: Arc<dyn PeerConnector>) -> Self {
        Self { connector, dialects: DialectRegistry::standard(), defaults: PullDefaults::default() }
    }

    /// The same factory with `defaults` for every session it opens
    /// (`webrtc.ice_servers`, the timeouts, the port range, the address
    /// filters).
    #[must_use]
    pub fn with_defaults(mut self, defaults: PeerConfig) -> Self {
        self.defaults = PullDefaults::new(defaults);
        self
    }

    /// The handle on the defaults this factory's sources start from: a change
    /// made through it (`webrtc.ice_servers` replaced while the server runs)
    /// reaches every session opened after it, in sources already built.
    pub fn defaults(&self) -> PullDefaults {
        self.defaults.clone()
    }

    /// The same factory with another set of dialects.
    #[must_use]
    pub fn with_dialects(mut self, dialects: DialectRegistry) -> Self {
        self.dialects = dialects;
        self
    }
}

impl SourceFactory for PullFactory {
    fn schemes(&self) -> &[&'static str] {
        &SCHEMES
    }

    fn build(&self, source: &SourceSpec, _ctx: &FactoryCtx) -> Result<Arc<dyn SourceDriver>, SpecError> {
        let parsed = spec::parse(source, &self.dialects)?;
        Ok(Arc::new(PullDriver::new(parsed, self.connector.clone(), self.defaults.clone(), source.redacted())))
    }
}
