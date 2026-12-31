//! The delivery engine (F23, `docs/HOOKS.md`): events go in through
//! [`Engine::emit`], each endpoint whose rule matches gets a bounded queue and
//! a task, and the transport sends. At least once, never more than `retries + 1`
//! attempts of one event to one endpoint; the media path is never touched:
//! `emit` takes a few short locks and wakes a task, it never waits for a
//! receiver.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::Value;
use tokio::sync::{Notify, Semaphore, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::config::{ConfigError, Endpoint};
use crate::deliver::{EndpointEnv, Item, prepare};
use crate::event::{EventFactory, HookEvent, ServerInfo};
use crate::guard::fair_shares;
use crate::guard::{Breaker, TokenBucket};
use crate::kind::EventKind;
use crate::queue::{Pushed, Queue};
use crate::retry::{Verdict, classify};
use crate::scrub::scrub_excerpt;
use crate::section::{HooksConfig, ResolvedEnv};
use crate::stats::{AttemptUpdate, DeliveryRecord, DropReason, EndpointStats, Outcome, Snapshot};
use crate::transport::Transport;
use crate::watch::{Derived, Observer, WatchConfig};
use crate::worker::unix_secs;

pub(crate) use crate::event::now_ms as unix_ms;

/// A warning about an endpoint is logged at most this often.
const WARN_EVERY: Duration = Duration::from_secs(60);

/// One endpoint, running.
pub(crate) struct EndpointRuntime {
    pub(crate) endpoint: Endpoint,
    pub(crate) env: EndpointEnv,
    queue: Mutex<Queue>,
    bucket: Mutex<TokenBucket>,
    breaker: Mutex<Breaker>,
    pub(crate) wake: Notify,
    pub(crate) stats: EndpointStats,
    last_warn: Mutex<Option<Instant>>,
    last_outage_warn: Mutex<Option<Instant>>,
    /// The outage in the log has not been said to be over yet.
    outage_logged: AtomicBool,
    /// Requests this endpoint may have in flight: its `concurrency`, or its
    /// share of `hooks.max_in_flight` when the endpoints ask for more.
    pub(crate) slots: usize,
}

impl EndpointRuntime {
    pub(crate) fn lock_queue(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn lock_breaker(&self) -> MutexGuard<'_, Breaker> {
        self.breaker.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether a warning may be logged now (one a minute per endpoint).
    pub(crate) fn warn_due(&self, now: Instant) -> bool {
        Self::due(&self.last_warn, now)
    }

    /// The breaker opened. A receiver that flaps opens it every few seconds:
    /// the log says so once a minute and the counter holds every time.
    pub(crate) fn log_outage(&self, now: Instant) {
        if Self::due(&self.last_outage_warn, now) {
            self.outage_logged.store(true, Ordering::Relaxed);
            tracing::warn!(endpoint = %self.endpoint.name, "endpoint failing: one request at a time until one succeeds");
        }
    }

    /// The breaker closed: said only for an outage the log holds.
    pub(crate) fn log_recovery(&self) {
        if self.outage_logged.swap(false, Ordering::Relaxed) {
            tracing::info!(endpoint = %self.endpoint.name, "endpoint answers again");
        }
    }

    fn due(limiter: &Mutex<Option<Instant>>, now: Instant) -> bool {
        let mut last = limiter.lock().unwrap_or_else(PoisonError::into_inner);
        if last.is_some_and(|at| now.saturating_duration_since(at) < WARN_EVERY) {
            return false;
        }
        *last = Some(now);
        true
    }

    /// Queues one event for this endpoint if its rule takes it.
    fn accept(&self, event: &Arc<HookEvent>, now: Instant) {
        if !self.endpoint.events.matches_name(&event.type_name()) {
            return;
        }
        let groups = match &event.stream {
            Some(stream) => match self.endpoint.streams.select(stream) {
                Some(groups) => groups,
                None => return,
            },
            None if self.endpoint.streams.is_any() => Vec::new(),
            None => return,
        };
        let allowed = self.bucket.lock().unwrap_or_else(PoisonError::into_inner).take(now);
        self.stats.queued(DeliveryRecord {
            id: event.id.clone(),
            event: event.type_name(),
            stream: event.stream.clone(),
            seq: event.seq,
            time_ms: event.time_ms,
            attempts: 0,
            outcome: "pending",
            status: None,
            error_class: None,
            latency_ms: None,
            excerpt: None,
        });
        if !allowed {
            self.dropped(&event.id, DropReason::Rate, now);
            return;
        }
        let pushed = self.lock_queue().push(event.clone(), Arc::new(groups), now);
        match pushed {
            Pushed::Queued => {}
            Pushed::DroppedOldest(old) => self.dropped(&old.id, DropReason::Full, now),
            Pushed::Rejected => {
                self.dropped(&event.id, DropReason::Full, now);
                return;
            }
        }
        self.wake.notify_one();
    }

    fn dropped(&self, id: &str, reason: DropReason, now: Instant) {
        self.stats.dropped(reason, 1);
        self.stats.mark_dropped(id, reason);
        if self.warn_due(now) {
            let count = self.stats.snapshot().drops.get(reason as usize).copied().unwrap_or(0);
            tracing::warn!(endpoint = %self.endpoint.name, reason = reason.name(), count, "an event was dropped");
        }
    }
}

/// What the tasks share.
pub(crate) struct Shared {
    pub(crate) server_name: String,
    pub(crate) version: String,
    pub(crate) factory: EventFactory,
    pub(crate) transport: Arc<dyn Transport>,
    pub(crate) in_flight: Arc<Semaphore>,
    eps: Vec<Arc<EndpointRuntime>>,
    observer: Mutex<Observer>,
    stop: watch::Sender<bool>,
    stopped: AtomicBool,
    draining: AtomicBool,
}

impl Shared {
    pub(crate) fn is_draining(&self) -> bool {
        self.draining.load(Ordering::Relaxed)
    }

    fn route(&self, event: &Arc<HookEvent>) {
        let now = Instant::now();
        for endpoint in &self.eps {
            endpoint.accept(event, now);
        }
    }

    fn emit_derived(&self, derived: Vec<Derived>) {
        for item in derived {
            let event = Arc::new(self.factory.make(item.kind, item.stream.as_deref(), item.data));
            self.route(&event);
        }
    }
}

/// An endpoint, as the API lists it.
#[derive(Debug, Clone)]
pub struct EndpointReport {
    /// Its name.
    pub name: String,
    /// Its address as `scheme://host[:port]/...`.
    pub url: String,
    /// Compiled from `hooks.streams`.
    pub sugar: bool,
    /// Its counters.
    pub snapshot: Snapshot,
}

/// How a synthetic delivery ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestResult {
    /// The event's id.
    pub id: String,
    /// [`Outcome::Delivered`] or [`Outcome::Failed`].
    pub outcome: Outcome,
    /// The answer's status.
    pub status: Option<u16>,
    /// The failure's class.
    pub error_class: Option<String>,
    /// How long it took.
    pub latency_ms: u64,
}

/// The engine: cheap to clone, every clone is the same engine.
#[derive(Clone)]
pub struct Engine {
    shared: Arc<Shared>,
    tasks: Arc<Mutex<Vec<JoinHandle<()>>>>,
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Engine").field("endpoints", &self.shared.eps.len()).finish()
    }
}

impl Engine {
    /// Builds the engine and starts one task per endpoint. Call it inside a
    /// tokio runtime.
    ///
    /// # Errors
    /// An endpoint whose `headers_env` or `secret_env` was not resolved: it
    /// would be sent without its credential.
    pub fn start(
        config: &HooksConfig,
        env: Vec<ResolvedEnv>,
        transport: Arc<dyn Transport>,
        version: &str,
    ) -> Result<Self, ConfigError> {
        let now = Instant::now();
        let mut eps = Vec::new();
        let wanted: Vec<u32> = config.endpoints.iter().map(|e| e.concurrency).collect();
        if config.endpoints.len() > usize::try_from(config.max_in_flight).unwrap_or(usize::MAX) {
            tracing::warn!(
                "hooks.max_in_flight is below the number of endpoints: a hung receiver can delay the others"
            );
        }
        for (endpoint, slots) in config.endpoints.iter().zip(fair_shares(&wanted, config.max_in_flight)) {
            let resolved = env.iter().find(|e| e.endpoint == endpoint.name);
            let (headers, secrets, values) = resolved.map_or((Vec::new(), Vec::new(), Vec::new()), |r| {
                (r.headers.clone(), r.secrets.clone(), r.values.clone())
            });
            let wants_secret =
                usize::from(endpoint.secret_env.is_some()) + usize::from(endpoint.secret_env_next.is_some());
            if headers.len() < endpoint.headers_env.len() || secrets.len() < wants_secret {
                return Err(ConfigError::new(
                    format!("endpoints.{}", endpoint.name),
                    "the environment values were not read (resolve_env first)",
                ));
            }
            if endpoint.tls.insecure && endpoint.tls.pin_sha256.is_none() {
                tracing::warn!(endpoint = %endpoint.name, "tls.insecure is on: this endpoint's certificate is not checked");
            }
            let queue = Queue::new(
                usize::try_from(endpoint.queue).unwrap_or(256),
                endpoint.on_full,
                endpoint.ordered,
                Duration::from_secs(u64::from(endpoint.retry_window_seconds)),
            );
            eps.push(Arc::new(EndpointRuntime {
                endpoint: endpoint.clone(),
                env: EndpointEnv { headers, secrets, values },
                queue: Mutex::new(queue),
                bucket: Mutex::new(TokenBucket::new(
                    endpoint.rate_per_second,
                    endpoint.rate_per_second.saturating_mul(2),
                    now,
                )),
                breaker: Mutex::new(Breaker::new()),
                wake: Notify::new(),
                stats: EndpointStats::default(),
                last_warn: Mutex::new(None),
                last_outage_warn: Mutex::new(None),
                outage_logged: AtomicBool::new(false),
                slots: usize::try_from(slots).unwrap_or(1),
            }));
        }
        let (stop, stopped) = watch::channel(false);
        let watch_cfg = WatchConfig {
            keepalive_seconds: config.keepalive_seconds,
            unwatched_seconds: config.unwatched_seconds,
            source_failed_after: config.source_failed_after,
        };
        let observer = Observer::new(watch_cfg, now);
        let ticks = observer.needs_ticks();
        let shared = Arc::new(Shared {
            server_name: config.server_name.clone(),
            version: version.to_owned(),
            factory: EventFactory::new(),
            transport,
            in_flight: Arc::new(Semaphore::new(usize::try_from(config.max_in_flight).unwrap_or(32).max(1))),
            eps,
            observer: Mutex::new(observer),
            stop,
            stopped: AtomicBool::new(false),
            draining: AtomicBool::new(false),
        });
        let mut tasks = Vec::new();
        for endpoint in &shared.eps {
            tasks.push(tokio::spawn(endpoint.clone().run(shared.clone(), stopped.clone())));
        }
        if ticks {
            tasks.push(tokio::spawn(ticker(shared.clone(), stopped)));
        }
        Ok(Self { shared, tasks: Arc::new(Mutex::new(tasks)) })
    }

    /// Makes an event of this process: its sequence number, id and boot id.
    #[must_use]
    pub fn make(&self, kind: EventKind, stream: Option<&str>, data: Value) -> HookEvent {
        self.shared.factory.make(kind, stream, data)
    }

    /// The factory, for the events with a name of the caller's (`external.*`).
    #[must_use]
    pub fn factory(&self) -> &EventFactory {
        &self.shared.factory
    }

    /// Gives the engine an event. Never blocks, never fails: a receiver that
    /// is slow costs the queue of its endpoint, nobody else.
    pub fn emit(&self, event: HookEvent) {
        if self.shared.stopped.load(Ordering::Relaxed) {
            return;
        }
        let event = Arc::new(event);
        let derived =
            self.shared.observer.lock().unwrap_or_else(PoisonError::into_inner).observe(&event, Instant::now());
        self.shared.route(&event);
        self.shared.emit_derived(derived);
    }

    /// [`Engine::make`] then [`Engine::emit`].
    pub fn emit_kind(&self, kind: EventKind, stream: Option<&str>, data: Value) {
        self.emit(self.make(kind, stream, data));
    }

    /// Every endpoint and its counters.
    #[must_use]
    pub fn status(&self) -> Vec<EndpointReport> {
        self.shared
            .eps
            .iter()
            .map(|ep| EndpointReport {
                name: ep.endpoint.name.clone(),
                url: ep.endpoint.url.to_string(),
                sugar: ep.endpoint.sugar,
                snapshot: ep.stats.snapshot(),
            })
            .collect()
    }

    /// The ring of one endpoint or of all, newest first. `None`: no such endpoint.
    #[must_use]
    pub fn deliveries(&self, endpoint: Option<&str>, limit: usize) -> Option<Vec<(String, DeliveryRecord)>> {
        let eps: Vec<&Arc<EndpointRuntime>> = match endpoint {
            Some(name) => vec![self.shared.eps.iter().find(|ep| ep.endpoint.name == name)?],
            None => self.shared.eps.iter().collect(),
        };
        let mut all: Vec<(String, DeliveryRecord)> = eps
            .iter()
            .flat_map(|ep| ep.stats.deliveries(limit).into_iter().map(|r| (ep.endpoint.name.clone(), r)))
            .collect();
        all.sort_by(|a, b| b.1.seq.cmp(&a.1.seq).then_with(|| a.0.cmp(&b.0)));
        all.truncate(limit);
        Some(all)
    }

    /// Drops the events waiting for one endpoint or for all (the ones being
    /// sent finish). `None`: no such endpoint.
    pub fn flush(&self, endpoint: Option<&str>) -> Option<u64> {
        let eps: Vec<&Arc<EndpointRuntime>> = match endpoint {
            Some(name) => vec![self.shared.eps.iter().find(|ep| ep.endpoint.name == name)?],
            None => self.shared.eps.iter().collect(),
        };
        let mut total = 0u64;
        for ep in eps {
            let gone = ep.lock_queue().drain_waiting();
            for event in &gone {
                ep.stats.mark_dropped(&event.id, DropReason::Flushed);
            }
            let count = u64::try_from(gone.len()).unwrap_or(u64::MAX);
            ep.stats.dropped(DropReason::Flushed, count);
            total += count;
            ep.wake.notify_one();
        }
        Some(total)
    }

    /// Sends one event to one endpoint now, outside its queue and its rule,
    /// once, and says how it went. `None`: no such endpoint.
    pub async fn test(&self, endpoint: &str, event: HookEvent) -> Option<TestResult> {
        let ep = self.shared.eps.iter().find(|ep| ep.endpoint.name == endpoint)?.clone();
        let server = ServerInfo { name: &self.shared.server_name, version: &self.shared.version };
        let item = Item { event: &event, groups: &[], failed: 0 };
        let id = event.id.clone();
        ep.stats.queued(DeliveryRecord {
            id: id.clone(),
            event: event.type_name(),
            stream: event.stream.clone(),
            seq: event.seq,
            time_ms: event.time_ms,
            attempts: 0,
            outcome: "pending",
            status: None,
            error_class: None,
            latency_ms: None,
            excerpt: None,
        });
        let prepared = prepare(&ep.endpoint, &ep.env, server, self.shared.factory.boot_id(), &[item], unix_secs());
        let started = Instant::now();
        let (result, needles) = match prepared {
            Ok(p) => (self.shared.transport.send(&ep.endpoint.name, p.request).await, p.needles),
            Err(_) => (Err(crate::transport::TransportError::Invalid("the address".into())), Vec::new()),
        };
        let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let verdict = classify(&result, unix_secs());
        let mut needles = needles;
        needles.extend(ep.env.values.iter().cloned());
        let needle_refs: HashSet<&str> = needles.iter().map(String::as_str).collect();
        let needle_refs: Vec<&str> = needle_refs.into_iter().collect();
        let (status, excerpt) = match &result {
            Ok(reply) => {
                (Some(reply.status), Some(scrub_excerpt(&reply.excerpt, &needle_refs)).filter(|t| !t.is_empty()))
            }
            Err(_) => (None, None),
        };
        let (outcome, error_class) = match verdict {
            Verdict::Delivered => (Outcome::Delivered, None),
            Verdict::Retry { why, .. } | Verdict::Final(why) => (Outcome::Failed, Some(why.name())),
        };
        let update = AttemptUpdate { status, error_class: error_class.clone(), latency_ms, excerpt };
        ep.stats.attempt(&id, outcome, &update, unix_ms());
        Some(TestResult { id, outcome, status, error_class, latency_ms })
    }

    /// Stops: gives the queues `deadline` to empty (partial batches go out at
    /// once), then drops what is left, counted as `shutdown`. Returns how many
    /// events were dropped. Emits after this are ignored.
    pub async fn shutdown(&self, deadline: Duration) -> u64 {
        self.shared.draining.store(true, Ordering::Relaxed);
        for ep in &self.shared.eps {
            ep.wake.notify_one();
        }
        let until = Instant::now() + deadline;
        while Instant::now() < until && self.shared.eps.iter().any(|ep| !ep.lock_queue().is_empty()) {
            tokio::time::sleep(Duration::from_millis(5).min(until.saturating_duration_since(Instant::now()))).await;
        }
        self.shared.stopped.store(true, Ordering::Relaxed);
        let _ = self.shared.stop.send(true);
        let tasks: Vec<JoinHandle<()>> =
            std::mem::take(&mut *self.tasks.lock().unwrap_or_else(PoisonError::into_inner));
        // One second for all of them together: the bound does not grow with
        // the number of endpoints.
        let stopped_by = Instant::now() + Duration::from_secs(1);
        for task in tasks {
            let _ = tokio::time::timeout_at(stopped_by, task).await;
        }
        let index = DropReason::Shutdown as usize;
        self.shared.eps.iter().map(|ep| ep.stats.snapshot().drops.get(index).copied().unwrap_or(0)).sum()
    }
}

/// The engine's own clock: the keepalive and the unwatched streams.
async fn ticker(shared: Arc<Shared>, mut stop: watch::Receiver<bool>) {
    let mut interval = tokio::time::interval(Duration::from_secs(1));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = stop.changed() => return,
            _ = interval.tick() => {}
        }
        let derived = shared.observer.lock().unwrap_or_else(PoisonError::into_inner).tick(Instant::now());
        shared.emit_derived(derived);
    }
}

#[cfg(test)]
#[path = "engine_tests.rs"]
mod tests;
