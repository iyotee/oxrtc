//! The metrics page's wiring (F21O3, D166): what the binary tells the API's
//! `/metrics` about the hub, and the listener of `metrics.listen`.
//!
//! [`HubSource`] reads the hub's streams, sources, consumers and limits once
//! per scrape (the scraper shares one render for `metrics.cache_ms`, so a
//! page costs one walk however many dashboards ask) and writes them as
//! oxrtc's own families and, for MediaMTX's, as the paths and sessions of
//! `oxrtc_metrics::compat`.
//!
//! A hub consumer's byte count goes away with the consumer, and a Prometheus
//! counter must not fall when a reader leaves: [`Tally`] keeps what each
//! stream's consumers delivered, summed as they were seen, so the totals only
//! grow. A reader that connects and leaves between two scrapes is not seen:
//! the totals count what was delivered to readers present at a scrape.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use oxrtc_api::ApiState;
use oxrtc_core::{CancellationToken, ConsumerSnapshot, Hub, SourceSnapshot, SourceState, StreamSnapshot};
use oxrtc_metrics::Builder;
use oxrtc_metrics::compat::{ForwardItem, Input, Num, PathItem, Record, Section};
use tokio::net::TcpListener;
use tokio_util::task::TaskTracker;

use crate::app::StartError;
use crate::listen;
use oxrtc_api::config::Config;

/// The states a source is in, in the order the state-set gauge lists them.
const STATES: [&str; 7] = ["idle", "connecting", "waking", "running", "publishing", "retrying", "failed"];

/// What the consumers of one stream delivered, as the scrapes saw it.
#[derive(Clone, Copy, Default)]
struct Totals {
    bytes: u64,
    frames: u64,
    dropped: u64,
}

/// Whether a consumer kind is the server's own and not a reader's: the
/// preload that holds a source, the probe that asks what it carries, and the
/// internal ones. They read the stream and throw the media away, so the bytes
/// "delivered" to them are not bytes anyone received: counted, a stream held
/// by `preload:` would show twice the traffic its one viewer gets (measured
/// against MediaMTX, whose path counts its readers only).
fn internal(kind: &str) -> bool {
    matches!(kind, "preload" | "probe" | "internal")
}

/// The totals by stream, and what each reader had delivered when it was
/// last seen.
#[derive(Default)]
struct Tally {
    seen: HashMap<(String, u64), Totals>,
    streams: HashMap<String, Totals>,
}

impl Tally {
    /// Adds what the consumers of `snapshot` delivered since the last scrape.
    fn add(&mut self, snapshot: &StreamSnapshot) {
        let total = self.streams.entry(snapshot.name.clone()).or_default();
        let mut present = Vec::with_capacity(snapshot.consumers.len());
        for consumer in snapshot.consumers.iter().filter(|c| !internal(&c.kind)) {
            let key = (snapshot.name.clone(), consumer.id);
            let last = self.seen.get(&key).copied().unwrap_or_default();
            total.bytes = total.bytes.saturating_add(consumer.bytes.saturating_sub(last.bytes));
            total.frames = total.frames.saturating_add(consumer.frames.saturating_sub(last.frames));
            total.dropped = total.dropped.saturating_add(consumer.dropped.saturating_sub(last.dropped));
            self.seen.insert(
                key.clone(),
                Totals { bytes: consumer.bytes, frames: consumer.frames, dropped: consumer.dropped },
            );
            present.push(key);
        }
        self.seen.retain(|key, _| key.0 != snapshot.name || present.contains(key));
    }

    /// Forgets the streams that are gone.
    fn keep(&mut self, names: &[String]) {
        self.streams.retain(|name, _| names.contains(name));
        self.seen.retain(|(name, _), _| names.contains(name));
    }

    fn of(&self, stream: &str) -> Totals {
        self.streams.get(stream).copied().unwrap_or_default()
    }
}

/// MediaMTX's reader types for a consumer kind of oxrtc's: the section it
/// lists them in and its `readerType`.
fn reader_of(kind: &str) -> Option<(Section, &'static str)> {
    match kind {
        "rtsp" => Some((Section::RtspSession, "rtspSession")),
        "webrtc" => Some((Section::WebrtcSession, "webRTCSession")),
        other if other.starts_with("webrtc/") => Some((Section::WebrtcSession, "webRTCSession")),
        _ => None,
    }
}

/// The hub, as a page.
pub(crate) struct HubSource {
    hub: Arc<Hub>,
    version: String,
    started: SystemTime,
    tally: Mutex<Tally>,
    /// The log ring, whose per-level counts are `oxrtc_log_messages_total`.
    logs: Option<Arc<oxrtc_api::LogRing>>,
}

impl HubSource {
    pub(crate) fn new(hub: Arc<Hub>, version: &str, logs: Option<Arc<oxrtc_api::LogRing>>) -> Self {
        Self { hub, version: version.to_owned(), started: SystemTime::now(), tally: Mutex::new(Tally::default()), logs }
    }

    /// Every stream's snapshot, with the tally brought up to date.
    fn snapshots(&self) -> (Vec<StreamSnapshot>, Tally) {
        let mut snapshots: Vec<StreamSnapshot> = self.hub.streams().iter().map(|s| s.snapshot()).collect();
        snapshots.sort_by(|a, b| a.name.cmp(&b.name));
        let mut tally = self.tally.lock().unwrap_or_else(PoisonError::into_inner);
        for snapshot in &snapshots {
            tally.add(snapshot);
        }
        let names: Vec<String> = snapshots.iter().map(|s| s.name.clone()).collect();
        tally.keep(&names);
        let copy = Tally { seen: HashMap::new(), streams: tally.streams.clone() };
        (snapshots, copy)
    }
}

fn running(source: &SourceSnapshot) -> bool {
    matches!(source.state, SourceState::Running | SourceState::Publishing)
}

fn ready(snapshot: &StreamSnapshot) -> bool {
    snapshot.sources.iter().any(running)
}

impl oxrtc_api::MetricsSource for HubSource {
    fn collect(&self, out: &mut Builder) {
        let (snapshots, tally) = self.snapshots();
        out.gauge("oxrtc_build_info", "The version of this server, as a label.", &[("version", &self.version)], 1);
        let started = self.started.duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
        out.gauge_f("oxrtc_start_time_seconds", "When the server started, in seconds since the epoch.", &[], started);
        out.gauge("oxrtc_streams", "Streams the hub holds.", &[], snapshots.len() as u64);
        out.counter(
            "oxrtc_panics_total",
            "Panics since the server started: the workspace denies a panic on input, so a non-zero value is a bug.",
            &[],
            oxrtc_core::panics::count(),
        );
        for (kind, count) in oxrtc_core::tasks::census(0).by_kind {
            out.gauge(
                "oxrtc_tasks",
                "Long-lived tasks alive, by kind (GET /api/stack lists them).",
                &[("kind", kind)],
                count,
            );
        }
        if let Some(logs) = &self.logs {
            for (level, count) in oxrtc_api::LOG_LEVELS.iter().zip(logs.counts()) {
                out.counter(
                    "oxrtc_log_messages_total",
                    "Log messages the configured levels let through, by level.",
                    &[("level", level)],
                    count,
                );
            }
        }
        let mut by_kind: std::collections::BTreeMap<&str, u64> = std::collections::BTreeMap::new();
        for snapshot in &snapshots {
            out.gauge(
                "oxrtc_stream_ready",
                "1 when a source of the stream delivers media.",
                &[("stream", &snapshot.name)],
                u64::from(ready(snapshot)),
            );
            collect_sources(out, snapshot);
            let mut here: std::collections::BTreeMap<&str, u64> = std::collections::BTreeMap::new();
            for consumer in &snapshot.consumers {
                *here.entry(consumer.kind.as_str()).or_default() += 1;
                *by_kind.entry(consumer.kind.as_str()).or_default() += 1;
            }
            for (kind, count) in here {
                out.gauge(
                    "oxrtc_stream_consumers",
                    "Consumers of a stream, by kind.",
                    &[("stream", &snapshot.name), ("kind", kind)],
                    count,
                );
            }
            let total = tally.of(&snapshot.name);
            let labels = [("stream", snapshot.name.as_str())];
            out.counter(
                "oxrtc_stream_delivered_bytes_total",
                "Bytes delivered to the stream's readers (not the server's own preload, probe and internal consumers).",
                &labels,
                total.bytes,
            );
            out.counter(
                "oxrtc_stream_delivered_frames_total",
                "Frames delivered to its consumers.",
                &labels,
                total.frames,
            );
            out.counter(
                "oxrtc_stream_dropped_frames_total",
                "Frames its consumers lost for falling behind their queue budget.",
                &labels,
                total.dropped,
            );
        }
        for (kind, count) in by_kind {
            out.gauge("oxrtc_consumers", "Consumers of every stream, by kind.", &[("kind", kind)], count);
        }
        self.collect_limits(out);
    }

    fn compat(&self, sessions: bool) -> Input {
        let (snapshots, tally) = self.snapshots();
        let mut input = Input {
            enabled: vec![Section::RtspSession, Section::WebrtcSession],
            forwards: Vec::<ForwardItem>::new(),
            ..Input::default()
        };
        for snapshot in &snapshots {
            let total = tally.of(&snapshot.name);
            input.paths.push(PathItem {
                name: snapshot.name.clone(),
                ready: ready(snapshot),
                readers: snapshot
                    .consumers
                    .iter()
                    .filter_map(|c| reader_of(&c.kind))
                    .map(|(_, t)| t.to_owned())
                    .collect(),
                inbound_bytes: snapshot.sources.iter().map(|s| s.bytes).sum(),
                outbound_bytes: total.bytes,
                inbound_frames_in_error: snapshot.sources.iter().map(|s| s.rejected).sum(),
            });
            if sessions {
                input.records.extend(snapshot.consumers.iter().filter_map(|c| record(&snapshot.name, c)));
            }
        }
        input
    }
}

fn collect_sources(out: &mut Builder, snapshot: &StreamSnapshot) {
    for (at, source) in snapshot.sources.iter().enumerate() {
        let index = at.to_string();
        let labels = [("stream", snapshot.name.as_str()), ("source", index.as_str())];
        for state in STATES {
            let state_labels = [labels[0], labels[1], ("state", state)];
            out.gauge(
                "oxrtc_source_state",
                "1 for the state a source is in (idle, connecting, waking, running, publishing, retrying, failed).",
                &state_labels,
                u64::from(source.state.as_str() == state),
            );
        }
        out.counter(
            "oxrtc_source_frames_total",
            "Frames a source published since its stream was created.",
            &labels,
            source.frames,
        );
        out.counter(
            "oxrtc_source_bytes_total",
            "Bytes a source published since its stream was created.",
            &labels,
            source.bytes,
        );
        out.counter(
            "oxrtc_source_rejected_frames_total",
            "Frames refused as malformed or oversized.",
            &labels,
            source.rejected,
        );
        out.counter(
            "oxrtc_source_failures_total",
            "Failed connection attempts since the stream was created.",
            &labels,
            source.failures,
        );
        if let Some(age) = source.last_frame_age {
            out.gauge_f(
                "oxrtc_source_last_frame_age_seconds",
                "How long ago the last frame arrived on the current connection.",
                &labels,
                age.as_secs_f64(),
            );
        }
        out.gauge("oxrtc_source_demand", "Consumers and probes holding the source.", &labels, source.demand as u64);
    }
}

fn record(stream: &str, consumer: &ConsumerSnapshot) -> Option<Record> {
    let (section, _) = reader_of(&consumer.kind)?;
    Some(Record {
        section,
        id: format!("{stream}-{}", consumer.id),
        path: stream.to_owned(),
        state: "read".to_owned(),
        remote_addr: consumer.remote.clone().unwrap_or_default(),
        values: vec![
            ("outbound_bytes", Num::Int(consumer.bytes)),
            ("outbound_rtp_packets", Num::Int(consumer.frames)),
            ("outbound_rtp_packets_discarded", Num::Int(consumer.dropped)),
            ("outbound_frames_discarded", Num::Int(consumer.dropped)),
        ],
    })
}

impl HubSource {
    fn collect_limits(&self, out: &mut Builder) {
        let limits = self.hub.limits();
        for (name, value) in [
            ("max_streams", limits.max_streams as u64),
            ("max_sources_per_stream", limits.max_sources_per_stream as u64),
            ("max_consumers_per_stream", limits.max_consumers_per_stream as u64),
            ("max_frame_bytes", limits.max_frame_bytes as u64),
            ("gop_cache_bytes", limits.gop_cache_bytes as u64),
        ] {
            out.gauge("oxrtc_limit", "A configured limit of the hub.", &[("limit", name)], value);
        }
        out.gauge(
            "oxrtc_gaps_running",
            "Slates running for streams whose source is away.",
            &[],
            self.hub.gaps_running() as u64,
        );
        if let Some(budget) = self.hub.output_memory() {
            let snapshot = budget.snapshot();
            out.gauge(
                "oxrtc_output_memory_budget_bytes",
                "The output memory budget (api.output_memory).",
                &[],
                snapshot.budget,
            );
            out.gauge("oxrtc_output_memory_held_bytes", "Bytes the readers' queues hold.", &[], snapshot.held);
            out.gauge("oxrtc_output_memory_readers", "Readers drawing from the budget.", &[], snapshot.readers as u64);
            out.counter(
                "oxrtc_output_memory_skips_total",
                "Readers the budget made skip to their next keyframe since the start.",
                &[],
                snapshot.skips,
            );
        }
    }
}

/// Binds `metrics.listen` when the section is on and has an address of its
/// own; `None` otherwise (the page is then on the API's listener).
pub(crate) async fn bind(config: &Config) -> Result<Option<(TcpListener, SocketAddr)>, StartError> {
    let section = &config.metrics;
    if !section.enabled || section.listen.is_empty() {
        return Ok(None);
    }
    let addr = listen::parse("metrics.listen", &section.listen).map_err(StartError::Config)?;
    let listener =
        TcpListener::bind(addr).await.map_err(|source| StartError::Bind { what: "metrics.listen", addr, source })?;
    let bound = listener.local_addr().unwrap_or(addr);
    Ok(Some((listener, bound)))
}

/// `api` with the metrics page when `metrics.enabled`.
pub(crate) fn apply(
    config: &Config,
    api: ApiState,
    hub: &Arc<Hub>,
    version: &str,
    logs: Option<Arc<oxrtc_api::LogRing>>,
) -> Result<ApiState, StartError> {
    let section = &config.metrics;
    let Some(auth) = section.auth().map_err(|e| StartError::Config(e.to_string()))? else { return Ok(api) };
    if auth == oxrtc_api::Auth::Unauthenticated {
        // An open page is an explicit opt-in, and a logged one (D7).
        tracing::warn!(
            "metrics: no credentials (metrics.allow_unauthenticated: true): anyone who reaches the page can read it"
        );
    }
    let dedicated = !section.listen.is_empty();
    Ok(api.with_metrics(section, auth, dedicated, Arc::new(HubSource::new(hub.clone(), version, logs))))
}

/// Serves the page on its own listener.
pub(crate) fn serve(listener: TcpListener, api: &ApiState, cancel: CancellationToken, tasks: &TaskTracker) {
    let router = oxrtc_api::metrics_router(api.clone());
    tasks.spawn(async move {
        let limits = oxrtc_api::ServeLimits::default();
        if let Err(error) = oxrtc_api::serve_with_limits(listener, router, cancel, limits).await {
            tracing::error!("metrics: server stopped: {error}");
        }
    });
}

#[cfg(test)]
#[path = "observe_tests.rs"]
mod tests;
