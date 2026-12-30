//! A stream's demand, told to the application: `stream.demand` when it goes
//! from 0 to 1 and `stream.undemand` once it has been back at 0 for the
//! stream's close-after time (HKC2, D232).
//!
//! MediaMTX launches `runOnDemand` when the first reader of a path arrives
//! and `runOnUnDemand` `runOnDemandCloseAfter` after the last one left; a
//! reader that comes back inside that time cancels it, and a reader that
//! times out waiting for the path ends the demand at once (measured on
//! 1.21.3, `docs/plans` F23 section 2.1). This module is that clock, with no
//! I/O: the application's [`DemandObserver`] (the web-hook engine's) is told,
//! and it must return at once.
//!
//! The count is the stream's, not a source's: a reader probing two sources
//! is one demand on the stream. The sources hold one [`StreamDemand`] per
//! stream (made by the hub), count into it when a consumer takes them and
//! out of it when the consumer lets go.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::runtime::Handle;

/// Why a stream's demand ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UndemandReason {
    /// No consumer for the close-after time (MediaMTX `runOnUnDemand` after
    /// `runOnDemandCloseAfter`).
    Idle,
    /// A reader of a gated stream gave up waiting for the tracks (MediaMTX
    /// launches `runOnUnDemand` at its start timeout).
    TimedOut,
    /// The stream was removed while it had demand.
    Closed,
}

impl UndemandReason {
    /// The word the event carries in `data.reason`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::TimedOut => "timeout",
            Self::Closed => "closed",
        }
    }
}

/// What an application puts on the hub to hear of the demand
/// ([`crate::Hub::set_demand_observer`]). Both calls come from the thread
/// that took or released the demand and must return at once: the web-hook
/// engine hands the event to a queue.
pub trait DemandObserver: Send + Sync + 'static {
    /// The demand of `stream` went from 0 to 1 (a reader or a preload).
    fn demand(&self, stream: &str);

    /// The demand of `stream` ended, after [`UndemandReason`].
    fn undemand(&self, stream: &str, reason: UndemandReason);
}

#[derive(Debug, Default)]
struct State {
    /// Consumers held across the stream's sources.
    total: usize,
    /// Bumped by each consumer taken: an expiry armed earlier is void.
    generation: u64,
    /// `demand` was told and `undemand` was not yet.
    announced: bool,
    /// The stream is gone: nothing more is told.
    closed: bool,
}

/// One stream's demand, shared by its sources.
pub(crate) struct StreamDemand {
    stream: String,
    observer: Arc<dyn DemandObserver>,
    state: Mutex<State>,
}

impl StreamDemand {
    pub(crate) fn new(stream: &str, observer: Arc<dyn DemandObserver>) -> Arc<Self> {
        Arc::new(Self { stream: stream.to_owned(), observer, state: Mutex::new(State::default()) })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A consumer took a source. Tells `demand` when none was announced:
    /// a reader coming back inside the close-after time announces nothing,
    /// and one coming after a time-out announces again.
    pub(crate) fn up(&self) {
        let tell = {
            let mut state = self.lock();
            state.total += 1;
            state.generation += 1;
            let tell = !state.announced && !state.closed;
            state.announced |= tell;
            tell
        };
        if tell {
            self.observer.demand(&self.stream);
        }
    }

    /// A consumer let go of a source. When it was the last, arms the
    /// `undemand` for `grace` later and returns the generation to give
    /// [`Self::expire`] (a source stopping on the same clock calls it first,
    /// so that the event is told before the stop).
    pub(crate) fn down(self: &Arc<Self>, grace: Duration) -> Option<u64> {
        let generation = {
            let mut state = self.lock();
            state.total = state.total.saturating_sub(1);
            if state.total > 0 || !state.announced || state.closed {
                return None;
            }
            state.generation
        };
        match Handle::try_current() {
            Ok(handle) => {
                let this = self.clone();
                handle.spawn(async move {
                    tokio::time::sleep(grace).await;
                    this.expire(generation);
                });
            }
            Err(_) => self.expire(generation),
        }
        Some(generation)
    }

    /// Tells `undemand` if the demand is still at 0 since `generation`.
    pub(crate) fn expire(&self, generation: u64) {
        let tell = {
            let mut state = self.lock();
            let tell = state.total == 0 && state.generation == generation && state.announced && !state.closed;
            if tell {
                state.announced = false;
            }
            tell
        };
        if tell {
            self.observer.undemand(&self.stream, UndemandReason::Idle);
        }
    }

    /// A reader of the stream gave up waiting for its tracks: the demand ends
    /// at once, whoever still holds a source (the next reader announces it
    /// again). The source itself stays up until its own close-after time.
    pub(crate) fn timed_out(&self) {
        self.end(UndemandReason::TimedOut, false);
    }

    /// The stream was removed.
    pub(crate) fn close(&self) {
        self.end(UndemandReason::Closed, true);
    }

    fn end(&self, reason: UndemandReason, close: bool) {
        let tell = {
            let mut state = self.lock();
            let tell = state.announced && !state.closed;
            state.announced = false;
            state.closed |= close;
            tell
        };
        if tell {
            self.observer.undemand(&self.stream, reason);
        }
    }
}
