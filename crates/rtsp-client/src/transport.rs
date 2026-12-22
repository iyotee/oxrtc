//! The automatic transport's memory (F13C3, D144): UDP first, TCP when UDP does
//! not work, and what a source remembers of that.
//!
//! MediaMTX's `rtspTransport: automatic` (measured on 1.21.3: `scripts/
//! rtsp_auto_measure.py`) tries UDP, answers a 461 to SETUP with TCP on the
//! same connection, and switches to TCP when no UDP packet arrives within 3 s
//! of PLAY. It forgets all of it with the connection: after a drop, the next
//! run (5 s later) pays the same 3 s of silence again. Here the source keeps
//! what it learned: after a fallback it reads over TCP for a while and tries
//! UDP again only when that while is over, the while doubling each time UDP
//! fails again, up to an hour, so a camera or a network that cannot do UDP
//! costs one probe an hour, not one per reconnection.
//!
//! The policy is pure state on tokio's clock (a test pauses it); the driver
//! (`auto.rs`) asks it and tells it what happened.

use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use tokio::time::Instant;

/// How one attempt carries the media.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Wire {
    Tcp,
    Udp,
}

impl Wire {
    /// The name `/api/streams` and the logs use.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Tcp => "tcp",
            Self::Udp => "udp",
        }
    }
}

/// How long a source reads over TCP after UDP failed the first time.
pub(crate) const FIRST_MEMORY: Duration = Duration::from_secs(60);

/// The longest a source stays on TCP before trying UDP again.
pub(crate) const MAX_MEMORY: Duration = Duration::from_secs(3600);

/// A UDP session that lasted this long (and delivered) proved UDP: what the
/// source has learned against it is forgotten. A shorter one proves nothing: a
/// network that carries UDP for a second and then drops it must not reset the
/// spacing and drive a probe per reconnection.
pub(crate) const HEALTHY_AFTER: Duration = Duration::from_secs(30);

#[derive(Debug, Default)]
struct State {
    /// How many times in a row UDP has failed.
    strikes: u32,
    /// Until when the source reads over TCP.
    tcp_until: Option<Instant>,
}

/// What one source has learned about whether UDP works to its camera.
#[derive(Debug, Default)]
pub(crate) struct AutoPolicy(Mutex<State>);

impl AutoPolicy {
    /// How the next attempt is carried: UDP unless a recent failure of UDP
    /// has not been forgotten yet.
    pub(crate) fn pick(&self) -> Wire {
        let state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        match state.tcp_until {
            Some(until) if Instant::now() < until => Wire::Tcp,
            _ => Wire::Udp,
        }
    }

    /// UDP failed (a 461, a silence): TCP for [`memory`] of the failures so
    /// far, which is returned.
    pub(crate) fn fell_back(&self) -> Duration {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        state.strikes = state.strikes.saturating_add(1);
        let memory = memory(state.strikes);
        state.tcp_until = Some(Instant::now() + memory);
        memory
    }

    /// A UDP session has played for [`HEALTHY_AFTER`]: UDP works here.
    pub(crate) fn held(&self) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = State::default();
    }

    /// How much longer TCP is kept, while it is.
    pub(crate) fn remaining(&self) -> Option<Duration> {
        let state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        state.tcp_until.and_then(|until| until.checked_duration_since(Instant::now())).filter(|left| !left.is_zero())
    }
}

/// How long TCP is kept after the `strikes`th failure in a row: a minute, then
/// doubling, to an hour.
pub(crate) fn memory(strikes: u32) -> Duration {
    let doublings = strikes.saturating_sub(1).min(16);
    FIRST_MEMORY.saturating_mul(1 << doublings).min(MAX_MEMORY)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_new_source_tries_udp() {
        assert_eq!(AutoPolicy::default().pick(), Wire::Udp);
    }

    #[tokio::test(start_paused = true)]
    async fn after_a_fallback_tcp_is_kept_until_the_memory_is_over() {
        let policy = AutoPolicy::default();
        assert_eq!(policy.fell_back(), FIRST_MEMORY);
        assert_eq!(policy.pick(), Wire::Tcp);
        tokio::time::advance(FIRST_MEMORY - Duration::from_secs(1)).await;
        assert_eq!(policy.pick(), Wire::Tcp);
        tokio::time::advance(Duration::from_secs(2)).await;
        assert_eq!(policy.pick(), Wire::Udp, "UDP is tried again once the memory is over");
    }

    #[tokio::test(start_paused = true)]
    async fn each_failure_in_a_row_doubles_the_memory_up_to_an_hour() {
        let policy = AutoPolicy::default();
        let spacings: Vec<u64> = (0..9).map(|_| policy.fell_back().as_secs()).collect();
        assert_eq!(spacings, [60, 120, 240, 480, 960, 1920, 3600, 3600, 3600]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_healthy_udp_session_forgets_what_was_learned() {
        let policy = AutoPolicy::default();
        policy.fell_back();
        policy.fell_back();
        policy.held();
        assert_eq!(policy.pick(), Wire::Udp);
        assert_eq!(policy.fell_back(), FIRST_MEMORY, "the spacing starts over");
    }

    #[tokio::test(start_paused = true)]
    async fn a_network_that_always_fails_udp_is_probed_a_few_times_an_hour_not_per_reconnection() {
        // The source reconnects every 5 s (the supervisor's short cadence) for
        // two hours, and UDP never works: how many attempts take UDP?
        let policy = AutoPolicy::default();
        let (mut probes, mut ticks) = (0, 0);
        while ticks < 2 * 3600 / 5 {
            if policy.pick() == Wire::Udp {
                probes += 1;
                policy.fell_back();
            }
            tokio::time::advance(Duration::from_secs(5)).await;
            ticks += 1;
        }
        // 60 + 120 + 240 + 480 + 960 + 1920 s is 3780 s, then one an hour.
        assert!((7..=9).contains(&probes), "{probes} UDP probes in two hours");
    }

    #[tokio::test(start_paused = true)]
    async fn a_network_that_carries_udp_for_a_moment_does_not_reset_the_spacing() {
        // Each time UDP delivered but died before HEALTHY_AFTER: `held` is not
        // called, so the failures keep counting.
        let policy = AutoPolicy::default();
        policy.fell_back();
        policy.fell_back();
        assert_eq!(policy.fell_back(), Duration::from_secs(240));
    }

    #[test]
    fn the_memory_never_overflows() {
        assert_eq!(memory(0), FIRST_MEMORY);
        assert_eq!(memory(u32::MAX), MAX_MEMORY);
    }
}
