//! The two guards of an endpoint: the token bucket that bounds how fast
//! events are accepted, and the circuit breaker that spaces the requests to a
//! receiver that keeps failing.

use std::time::Duration;

use tokio::time::Instant;

pub use oxrtc_core::rate::TokenBucket;

/// Failures in a row that make an endpoint suspect.
pub const SUSPECT_AFTER: u32 = 5;
/// The first spacing of the probes of a suspect endpoint.
pub const PROBE_FIRST: Duration = Duration::from_secs(1);
/// The longest spacing of the probes.
pub const PROBE_MAX: Duration = Duration::from_secs(60);

/// A change of the breaker's state, to log once and count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transition {
    /// Five failures in a row: one request at a time from now on.
    Suspect,
    /// A success: back to normal.
    Recovered,
}

#[derive(Debug)]
enum Mode {
    Closed,
    /// One request at a time, no sooner than `next`, `spacing` apart.
    Suspect {
        next: Instant,
        spacing: Duration,
        probing: bool,
    },
}

/// The breaker of one endpoint.
#[derive(Debug)]
pub struct Breaker {
    failures: u32,
    mode: Mode,
}

impl Default for Breaker {
    fn default() -> Self {
        Self::new()
    }
}

impl Breaker {
    /// Closed.
    #[must_use]
    pub fn new() -> Self {
        Self { failures: 0, mode: Mode::Closed }
    }

    /// Whether the endpoint is suspect.
    #[must_use]
    pub fn is_suspect(&self) -> bool {
        matches!(self.mode, Mode::Suspect { .. })
    }

    /// How many requests may start now, given `limit` and the ones in flight.
    #[must_use]
    pub fn allowance(&self, now: Instant, limit: usize, in_flight: usize) -> usize {
        match self.mode {
            Mode::Closed => limit.saturating_sub(in_flight),
            Mode::Suspect { next, probing, .. } => usize::from(!probing && in_flight == 0 && now >= next),
        }
    }

    /// When a suspect endpoint may be probed again.
    #[must_use]
    pub fn next_probe(&self) -> Option<Instant> {
        match self.mode {
            Mode::Suspect { next, probing: false, .. } => Some(next),
            _ => None,
        }
    }

    /// A request starts.
    pub fn started(&mut self) {
        if let Mode::Suspect { probing, .. } = &mut self.mode {
            *probing = true;
        }
    }

    /// A delivery succeeded.
    pub fn success(&mut self) -> Option<Transition> {
        self.failures = 0;
        let was = self.is_suspect();
        self.mode = Mode::Closed;
        was.then_some(Transition::Recovered)
    }

    /// A delivery failed (a failure of the receiver or of the path, not a
    /// refusal of one event).
    pub fn failure(&mut self, now: Instant) -> Option<Transition> {
        self.failures = self.failures.saturating_add(1);
        match &mut self.mode {
            Mode::Closed if self.failures >= SUSPECT_AFTER => {
                self.mode = Mode::Suspect { next: now + PROBE_FIRST, spacing: PROBE_FIRST, probing: false };
                Some(Transition::Suspect)
            }
            Mode::Closed => None,
            Mode::Suspect { next, spacing, probing } => {
                *spacing = (*spacing * 2).min(PROBE_MAX);
                *next = now + *spacing;
                *probing = false;
                None
            }
        }
    }
}

/// How many requests each endpoint may have in flight, so that together they
/// never ask for more than `max` and none waits for a slot another one holds:
/// a hung receiver costs its own share and nothing else. Endpoints asking for
/// less than an equal share keep what they ask; the rest is split between the
/// others. Every endpoint gets at least one (with more endpoints than `max`
/// the engine's global bound still holds, and is then shared).
#[must_use]
pub fn fair_shares(wanted: &[u32], max: u32) -> Vec<u32> {
    let mut shares = vec![1; wanted.len()];
    let mut order: Vec<(usize, u32)> = wanted.iter().copied().enumerate().collect();
    order.sort_by_key(|(_, want)| *want);
    let (mut left, mut open) = (max, u32::try_from(order.len()).unwrap_or(u32::MAX));
    for (at, want) in order {
        let share = want.min(left / open.max(1)).max(1);
        if let Some(slot) = shares.get_mut(at) {
            *slot = share;
        }
        left = left.saturating_sub(share);
        open = open.saturating_sub(1);
    }
    shares
}

#[cfg(test)]
#[path = "guard_tests.rs"]
mod tests;
