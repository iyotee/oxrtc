//! The two guards of an endpoint: the token bucket that bounds how fast
//! events are accepted, and the circuit breaker that spaces the requests to a
//! receiver that keeps failing.

use std::time::Duration;

use tokio::time::Instant;

/// Failures in a row that make an endpoint suspect.
pub const SUSPECT_AFTER: u32 = 5;
/// The first spacing of the probes of a suspect endpoint.
pub const PROBE_FIRST: Duration = Duration::from_secs(1);
/// The longest spacing of the probes.
pub const PROBE_MAX: Duration = Duration::from_secs(60);

/// A token bucket: `rate` tokens a second, `burst` at most.
#[derive(Debug)]
pub struct TokenBucket {
    rate: f64,
    burst: f64,
    tokens: f64,
    at: Instant,
}

impl TokenBucket {
    /// A full bucket.
    #[must_use]
    pub fn new(rate_per_second: u32, burst: u32, now: Instant) -> Self {
        let burst = f64::from(burst.max(1));
        Self { rate: f64::from(rate_per_second.max(1)), burst, tokens: burst, at: now }
    }

    /// Takes one token if there is one.
    pub fn take(&mut self, now: Instant) -> bool {
        let elapsed = now.saturating_duration_since(self.at).as_secs_f64();
        self.at = now;
        self.tokens = (self.tokens + elapsed * self.rate).min(self.burst);
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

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

#[cfg(test)]
#[path = "guard_tests.rs"]
mod tests;
