//! What the responder counts: what it answered and, as important, what it
//! dropped and for which reason. The service logs these; the tests read them.

use std::sync::atomic::{AtomicU64, Ordering};

/// What the responder counts: what it answered and, as important, what it
/// dropped and for which reason (the log reports these).
#[derive(Debug, Default)]
pub struct Counters {
    /// `ProbeMatches` sent.
    pub probes_answered: AtomicU64,
    /// `ResolveMatches` sent.
    pub resolves_answered: AtomicU64,
    /// Requests that matched no device (another type or scope).
    pub ignored_no_match: AtomicU64,
    /// Datagrams that were not a `Probe` or a `Resolve`, or were too long.
    pub ignored_other: AtomicU64,
    /// Requests from a source on no local subnet.
    pub dropped_spoofed: AtomicU64,
    /// Requests refused by the per-source or the global rate limit.
    pub dropped_rate: AtomicU64,
    /// Requests repeating a `MessageID` already answered.
    pub dropped_repeat: AtomicU64,
    /// Answers that could not be made to fit the size bound.
    pub dropped_size: AtomicU64,
    /// Requests that matched but had no address to give this prober.
    pub dropped_unreachable: AtomicU64,
    /// Multicast `Hello` messages produced.
    pub hellos: AtomicU64,
    /// Multicast `Bye` messages produced.
    pub byes: AtomicU64,
}

impl Counters {
    pub(crate) fn bump(counter: &AtomicU64) {
        counter.fetch_add(1, Ordering::Relaxed);
    }

    /// The count of everything dropped for a reason the operator should know.
    pub fn dropped(&self) -> u64 {
        [&self.dropped_spoofed, &self.dropped_rate, &self.dropped_repeat, &self.dropped_size, &self.dropped_unreachable]
            .iter()
            .map(|c| c.load(Ordering::Relaxed))
            .sum()
    }
}
