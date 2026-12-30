//! A stream's demand as web-hook events (HKC2, D232): `stream.demand` and
//! `stream.undemand`, told by the core's demand clock
//! ([`oxrtc_core::DemandObserver`]).
//!
//! MediaMTX's `runOnDemand` and `runOnUnDemand` are commands; here they are
//! two events like the others, so a rule (`hooks.streams.<n>.on_demand`, an
//! endpoint selecting `stream.*`) sends a request, and a gate
//! ([`oxrtc_core::SourceGate`]) is what wakes a camera. The order of MediaMTX
//! is kept: the demand event is handed to the engine before the gate is asked,
//! and the undemand event before the sources stop.

use std::sync::Arc;

use oxrtc_core::{DemandObserver, UndemandReason};
use serde_json::json;

use crate::engine::Engine;
use crate::kind::EventKind;

/// The core's observer for the hooks engine: hand it to
/// `Hub::set_demand_observer` before the streams are made.
pub struct DemandEvents {
    engine: Engine,
}

impl DemandEvents {
    /// An observer that emits into `engine`.
    #[must_use]
    pub fn new(engine: Engine) -> Arc<Self> {
        Arc::new(Self { engine })
    }
}

impl DemandObserver for DemandEvents {
    fn demand(&self, stream: &str) {
        self.engine.emit_kind(EventKind::StreamDemand, Some(stream), json!({}));
    }

    fn undemand(&self, stream: &str, reason: UndemandReason) {
        self.engine.emit_kind(EventKind::StreamUndemand, Some(stream), json!({ "reason": reason.as_str() }));
    }
}
