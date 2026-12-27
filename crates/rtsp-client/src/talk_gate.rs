//! The one memory of refused credentials a camera source has, shared by the
//! session that reads it and the one that talks to it (F12A3, R22).
//!
//! A camera that refused a login is not asked again before a delay, and the
//! delay doubles with each refusal in a row (a service locks an account that
//! insists; the hub's `auth_backoff_*` is the same rule for the reading
//! session). Without one memory a source that is read AND talked to would ask
//! twice as often: two sessions, two retry clocks. So a refusal met by either
//! session shuts both until the delay is over, and a login that works opens
//! them again.

use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use tokio::time::Instant;

/// The first delay after a refusal and the longest one: the hub's defaults for
/// `auth_backoff_initial` and `auth_backoff_max`.
pub(crate) const FIRST_DELAY: Duration = Duration::from_secs(30);
pub(crate) const LONGEST_DELAY: Duration = Duration::from_secs(600);

#[derive(Default)]
struct State {
    /// Refusals in a row.
    refusals: u32,
    /// No session dials the camera before this.
    until: Option<Instant>,
}

/// See the module.
#[derive(Default)]
pub(crate) struct AuthGate {
    state: Mutex<State>,
}

impl AuthGate {
    /// How long the camera must still be left alone, when it must.
    pub(crate) fn closed_for(&self) -> Option<Duration> {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.until.and_then(|until| until.checked_duration_since(Instant::now())).filter(|left| !left.is_zero())
    }

    /// The camera refused the credentials: it is left alone for twice as long
    /// as the last time, up to the longest delay.
    pub(crate) fn refused(&self) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let doublings = state.refusals.min(10);
        let delay = FIRST_DELAY.saturating_mul(1 << doublings).min(LONGEST_DELAY);
        state.refusals = state.refusals.saturating_add(1);
        state.until = Some(Instant::now() + delay);
    }

    /// The login worked: what was held against the camera is forgotten.
    pub(crate) fn accepted(&self) {
        *self.state.lock().unwrap_or_else(PoisonError::into_inner) = State::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_refusal_shuts_the_camera_for_a_delay_that_doubles_and_a_login_opens_it() {
        let gate = AuthGate::default();
        assert_eq!(gate.closed_for(), None);
        gate.refused();
        assert_eq!(gate.closed_for(), Some(FIRST_DELAY));
        tokio::time::advance(FIRST_DELAY + Duration::from_millis(1)).await;
        assert_eq!(gate.closed_for(), None, "the delay is over");
        gate.refused();
        assert_eq!(gate.closed_for(), Some(FIRST_DELAY * 2), "the second refusal in a row doubles it");
        for _ in 0..20 {
            gate.refused();
        }
        assert_eq!(gate.closed_for(), Some(LONGEST_DELAY), "it stops at the longest delay");
        gate.accepted();
        assert_eq!(gate.closed_for(), None);
        gate.refused();
        assert_eq!(gate.closed_for(), Some(FIRST_DELAY), "a login that worked started the count again");
    }
}
