//! The hub's limits, live (PLAN-F21-METRICS.md F21G2). The keys here are the
//! ones [`oxrtc_core::Hub::set_limits`] can move while the server runs:
//!
//! | key | what reads the new value |
//! |---|---|
//! | `api.max_streams` | the next stream to be created |
//! | `api.max_consumers_per_stream` | the next consumer to be admitted |
//! | `api.idle_grace_ms`, `api.transcode_idle_grace_ms` | the next time a source loses its last consumer |
//! | `webrtc.queue_max_mib`, `webrtc.queue_max_seconds` | the next viewer's queue |
//! | `rtsp.queue_max_mib`, `rtsp.queue_max_seconds` | the next reader's queue |
//! | `api.gop_cache_mib` | the next keyframe (a cached group that no longer fits is dropped at once) |
//!
//! A lowered limit refuses what comes next and cuts nobody. Every other limit
//! (`api.max_frame_mib` and the rest) was taken by what is running when it
//! started: no component claims it, so the engine reports it pending restart.

use std::sync::Arc;

use oxrtc_core::{Hub, Limits};

use super::{Applied, Change, Component, Prepared};

/// Applies the live limits to the hub.
pub struct LimitsComponent {
    hub: Arc<Hub>,
}

impl LimitsComponent {
    /// A component that changes `hub`'s limits.
    pub fn new(hub: Arc<Hub>) -> Self {
        Self { hub }
    }
}

struct PreparedLimits {
    hub: Arc<Hub>,
    wanted: Limits,
}

impl Prepared for PreparedLimits {
    fn commit(self: Box<Self>) -> Applied {
        let changed = self.hub.set_limits(&self.wanted);
        if !changed.is_empty() {
            tracing::info!(limits = %changed.join(","), "reload: limits applied");
        }
        Applied::default()
    }
}

impl Component for LimitsComponent {
    fn name(&self) -> &'static str {
        "limits"
    }

    fn prefixes(&self) -> &'static [&'static str] {
        &[
            "api.max_streams",
            "api.max_consumers_per_stream",
            "api.idle_grace_ms",
            "api.transcode_idle_grace_ms",
            "api.gop_cache_mib",
            "webrtc.queue_max_mib",
            "webrtc.queue_max_seconds",
            "rtsp.queue_max_mib",
            "rtsp.queue_max_seconds",
        ]
    }

    /// Never refuses: the parser bounded every value already, and the hub
    /// takes any of them.
    fn prepare(&self, change: &Change) -> Result<Box<dyn Prepared>, String> {
        Ok(Box::new(PreparedLimits { hub: self.hub.clone(), wanted: crate::app::hub_limits(&change.new) }))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use oxrtc_api::config::{Config, QueueLimits, StreamLimits};
    use oxrtc_core::Drivers;

    use super::*;

    fn config(streams: StreamLimits) -> Arc<Config> {
        let mut config = Config::default();
        config.api.streams = streams;
        Arc::new(config)
    }

    fn apply(component: &LimitsComponent, old: &Arc<Config>, new: &Arc<Config>) {
        let change = Change { keys: vec!["api.max_streams".into()], old: old.clone(), new: new.clone() };
        let done = component.prepare(&change).expect("never fails").commit();
        assert!(done.refused.is_empty() && done.baseline.is_none());
    }

    #[tokio::test]
    async fn the_live_limits_reach_the_hub_and_the_others_stay() {
        let started = config(StreamLimits::default());
        let hub = Hub::new(Drivers::default(), crate::app::hub_limits(&started));
        let component = LimitsComponent::new(hub.clone());
        let mut moved = Config::default();
        moved.api.streams = StreamLimits {
            max_streams: Some(7),
            max_consumers_per_stream: Some(9),
            idle_grace_ms: Some(1500),
            transcode_idle_grace_ms: Some(2500),
            gop_cache_mib: Some(3),
            // not live: read at start by every channel
            max_frame_mib: Some(1),
            max_dynamic_streams: None,
        };
        moved.webrtc.queue = QueueLimits { max_mib: Some(2), max_seconds: Some(4) };
        moved.rtsp.queue = QueueLimits { max_mib: Some(5), max_seconds: Some(6) };
        apply(&component, &started, &Arc::new(moved));
        let now = hub.limits();
        assert_eq!((now.max_streams, now.max_consumers_per_stream), (7, 9));
        assert_eq!(
            (now.idle_grace, now.transcode_idle_grace),
            (Duration::from_millis(1500), Duration::from_millis(2500))
        );
        assert_eq!(now.gop_cache_bytes, 3 * 1024 * 1024);
        assert_eq!((now.live_queue.max_bytes, now.live_queue.max_age), (2 * 1024 * 1024, Duration::from_secs(4)));
        assert_eq!(
            (now.recorder_queue.max_bytes, now.recorder_queue.max_age),
            (5 * 1024 * 1024, Duration::from_secs(6))
        );
        assert_eq!(now.max_frame_bytes, Limits::default().max_frame_bytes, "api.max_frame_mib needs a restart");
    }

    #[tokio::test]
    async fn a_key_removed_returns_to_the_default_and_the_same_candidate_twice_is_harmless() {
        let hub = Hub::new(Drivers::default(), Limits { max_consumers_per_stream: 3, ..Limits::default() });
        let component = LimitsComponent::new(hub.clone());
        let none = config(StreamLimits::default());
        apply(&component, &none, &none);
        apply(&component, &none, &none);
        assert_eq!(hub.limits().max_consumers_per_stream, Limits::default().max_consumers_per_stream);
    }

    #[test]
    fn every_prefix_is_a_key_the_parser_reads_and_the_others_are_not_claimed() {
        // A prefix the parser does not know would never match a change: the
        // table in the module's header and the parser agree.
        let component = LimitsComponent::new(Hub::new(Drivers::default(), Limits::default()));
        let yaml = "api:\n  max_streams: 4\n  max_consumers_per_stream: 4\n  idle_grace_ms: 4\n  \
                    transcode_idle_grace_ms: 4\n  gop_cache_mib: 4\nwebrtc:\n  queue_max_mib: 4\n  \
                    queue_max_seconds: 4\nrtsp:\n  queue_max_mib: 4\n  queue_max_seconds: 4\n";
        let (config, _) = oxrtc_api::config::parse(yaml).expect("the parser reads every claimed key");
        assert_eq!(config.api.streams.max_streams, Some(4));
        let claimed: Vec<String> = component.prefixes().iter().map(|p| (*p).to_owned()).collect();
        let plan = oxrtc_api::config::key_paths::plan(&claimed, &[component.prefixes()]);
        assert!(plan.unclaimed.is_empty(), "{plan:?}");
        let others = ["api.max_frame_mib".to_owned(), "api.max_connections".to_owned(), "api.listen".to_owned()];
        let plan = oxrtc_api::config::key_paths::plan(&others, &[component.prefixes()]);
        assert_eq!(plan.unclaimed, others, "a limit read at start is pending restart, not applied");
    }
}
