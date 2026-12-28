//! What an endpoint has done: counters by outcome and by drop reason, the last
//! success and failure, the latency of the last deliveries, and a ring of the
//! last 200 deliveries. Nothing here holds a URL, a header or a secret: the
//! excerpt is scrubbed before it arrives.

use std::collections::VecDeque;
use std::sync::Mutex;

/// Deliveries kept per endpoint.
pub const RING: usize = 200;
/// Latencies kept for the percentiles.
pub const LATENCIES: usize = 256;

/// How an attempt ended, as the stats count it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// A 2xx.
    Delivered,
    /// An attempt failed and another is scheduled.
    Retried,
    /// Given up: a final answer, or the attempts are used.
    Failed,
}

impl Outcome {
    /// Every outcome, in the order the API lists them.
    pub const ALL: [Outcome; 3] = [Outcome::Delivered, Outcome::Retried, Outcome::Failed];

    /// The word of the API and the log.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Delivered => "delivered",
            Self::Retried => "retried",
            Self::Failed => "failed",
        }
    }
}

/// Why an event was never delivered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropReason {
    /// The queue was full.
    Full,
    /// Older than the retry window when its turn came.
    Expired,
    /// The engine stopped before it was sent.
    Shutdown,
    /// The token bucket was empty.
    Rate,
    /// An operator flushed the queue.
    Flushed,
}

impl DropReason {
    /// Every reason, in the order the API lists them.
    pub const ALL: [DropReason; 5] =
        [DropReason::Full, DropReason::Expired, DropReason::Shutdown, DropReason::Rate, DropReason::Flushed];

    /// The word of the API and the log.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Expired => "expired",
            Self::Shutdown => "shutdown",
            Self::Rate => "rate",
            Self::Flushed => "flushed",
        }
    }

    const fn index(self) -> usize {
        self as usize
    }
}

/// One delivery of the ring.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryRecord {
    /// The event's id.
    pub id: String,
    /// The event's type.
    pub event: String,
    /// The stream.
    pub stream: Option<String>,
    /// The event's sequence number.
    pub seq: u64,
    /// When the event was made, Unix milliseconds.
    pub time_ms: u64,
    /// Attempts made.
    pub attempts: u32,
    /// `pending`, or an [`Outcome`]'s name.
    pub outcome: &'static str,
    /// The last answer's status.
    pub status: Option<u16>,
    /// The class of the last failure.
    pub error_class: Option<String>,
    /// The last attempt's duration.
    pub latency_ms: Option<u64>,
    /// The scrubbed start of the last answer.
    pub excerpt: Option<String>,
}

/// The counters of an endpoint, read at one instant.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Snapshot {
    /// Events that matched the endpoint's rule.
    pub events: u64,
    /// Waiting for a delivery.
    pub queue_depth: u64,
    /// Being sent.
    pub in_flight: u64,
    /// Attempts by outcome, in [`Outcome::ALL`] order.
    pub outcomes: [u64; 3],
    /// Events never delivered, in [`DropReason::ALL`] order.
    pub drops: [u64; 5],
    /// Last success, Unix milliseconds.
    pub last_success_ms: Option<u64>,
    /// Last failure, Unix milliseconds.
    pub last_failure_ms: Option<u64>,
    /// Last answer's status.
    pub last_status: Option<u16>,
    /// Class of the last failure.
    pub last_error_class: Option<String>,
    /// Median latency of the last deliveries.
    pub latency_p50_ms: Option<u64>,
    /// 99th percentile.
    pub latency_p99_ms: Option<u64>,
    /// The circuit breaker is open.
    pub suspect: bool,
    /// Times the endpoint became suspect.
    pub suspect_transitions: u64,
}

#[derive(Debug, Default)]
struct Inner {
    snapshot: Snapshot,
    latencies: VecDeque<u64>,
    ring: VecDeque<DeliveryRecord>,
}

/// The shared stats of one endpoint.
#[derive(Debug, Default)]
pub struct EndpointStats {
    inner: Mutex<Inner>,
}

fn percentile(sorted: &[u64], per_cent: usize) -> Option<u64> {
    if sorted.is_empty() {
        return None;
    }
    let at = ((sorted.len() - 1) * per_cent).div_ceil(100);
    sorted.get(at).copied()
}

impl EndpointStats {
    fn with<R>(&self, f: impl FnOnce(&mut Inner) -> R) -> Option<R> {
        self.inner.lock().ok().map(|mut inner| f(&mut inner))
    }

    /// An event matched and was queued: a `pending` record enters the ring.
    pub fn queued(&self, record: DeliveryRecord) {
        self.with(|inner| {
            inner.snapshot.events += 1;
            if inner.ring.len() >= RING {
                inner.ring.pop_front();
            }
            inner.ring.push_back(record);
        });
    }

    /// An attempt ended.
    pub fn attempt(&self, id: &str, outcome: Outcome, update: &AttemptUpdate, now_ms: u64) {
        self.with(|inner| {
            let snap = &mut inner.snapshot;
            if let Some(count) = snap.outcomes.get_mut(outcome as usize) {
                *count += 1;
            }
            snap.last_status = update.status;
            if outcome == Outcome::Delivered {
                snap.last_success_ms = Some(now_ms);
                snap.last_error_class = None;
            } else {
                snap.last_failure_ms = Some(now_ms);
                snap.last_error_class.clone_from(&update.error_class);
            }
            if inner.latencies.len() >= LATENCIES {
                inner.latencies.pop_front();
            }
            inner.latencies.push_back(update.latency_ms);
            let mut sorted: Vec<u64> = inner.latencies.iter().copied().collect();
            sorted.sort_unstable();
            inner.snapshot.latency_p50_ms = percentile(&sorted, 50);
            inner.snapshot.latency_p99_ms = percentile(&sorted, 99);
            if let Some(record) = inner.ring.iter_mut().rev().find(|r| r.id == id) {
                record.attempts += 1;
                record.outcome = outcome.name();
                record.status = update.status;
                record.error_class.clone_from(&update.error_class);
                record.latency_ms = Some(update.latency_ms);
                record.excerpt.clone_from(&update.excerpt);
            }
        });
    }

    /// Events that were never delivered.
    pub fn dropped(&self, reason: DropReason, count: u64) {
        self.with(|inner| {
            if let Some(slot) = inner.snapshot.drops.get_mut(reason.index()) {
                *slot += count;
            }
        });
    }

    /// An event dropped from the ring's record too: its outcome says why.
    pub fn mark_dropped(&self, id: &str, reason: DropReason) {
        self.with(|inner| {
            if let Some(record) = inner.ring.iter_mut().rev().find(|r| r.id == id) {
                record.outcome = reason.name();
            }
        });
    }

    /// The breaker changed state.
    pub fn suspect(&self, suspect: bool) {
        self.with(|inner| {
            if suspect && !inner.snapshot.suspect {
                inner.snapshot.suspect_transitions += 1;
            }
            inner.snapshot.suspect = suspect;
        });
    }

    /// The queue's depth and the requests in flight, set by the engine.
    pub fn depth(&self, queued: usize, in_flight: usize) {
        self.with(|inner| {
            inner.snapshot.queue_depth = u64::try_from(queued).unwrap_or(u64::MAX);
            inner.snapshot.in_flight = u64::try_from(in_flight).unwrap_or(u64::MAX);
        });
    }

    /// The counters now.
    #[must_use]
    pub fn snapshot(&self) -> Snapshot {
        self.with(|inner| inner.snapshot.clone()).unwrap_or_default()
    }

    /// The ring, newest first, at most `limit`.
    #[must_use]
    pub fn deliveries(&self, limit: usize) -> Vec<DeliveryRecord> {
        self.with(|inner| inner.ring.iter().rev().take(limit).cloned().collect()).unwrap_or_default()
    }
}

/// What an attempt tells the stats.
#[derive(Debug, Clone, Default)]
pub struct AttemptUpdate {
    /// The answer's status.
    pub status: Option<u16>,
    /// The failure's class.
    pub error_class: Option<String>,
    /// How long the attempt took.
    pub latency_ms: u64,
    /// The scrubbed start of the answer.
    pub excerpt: Option<String>,
}

#[cfg(test)]
#[path = "stats_tests.rs"]
mod tests;
