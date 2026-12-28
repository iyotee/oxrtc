//! The queue of one endpoint: bounded, with the events of one stream kept in
//! order. A pure data structure, driven by the engine's task; the clock is
//! the caller's (tokio's, so a test pauses it).
//!
//! An event stays in the queue while it is in flight and while it waits for a
//! retry, so the bound counts it, and the head of a stream is retried while the
//! events behind it wait: that is the order a receiver sees.

use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use tokio::time::Instant;

use crate::config::OnFull;
use crate::event::HookEvent;

/// One event queued, with what the endpoint's rule captured of its stream.
#[derive(Debug, Clone)]
pub struct Queued {
    /// The event, shared by every endpoint it is queued on.
    pub event: Arc<HookEvent>,
    /// The groups the stream selector captured (`g1`...).
    pub groups: Arc<Vec<String>>,
    /// Attempts that have failed so far.
    pub failed: u32,
    /// When it entered the queue.
    pub enqueued: Instant,
}

#[derive(Debug)]
enum State {
    Waiting(Instant),
    InFlight,
}

#[derive(Debug)]
struct Item {
    token: u64,
    queued: Queued,
    state: State,
}

/// What a push did.
#[derive(Debug)]
pub enum Pushed {
    /// Queued.
    Queued,
    /// Queued, and the oldest waiting event was dropped for it.
    DroppedOldest(Arc<HookEvent>),
    /// Not queued: the queue is full of events that cannot be dropped.
    Rejected,
}

/// An event handed to the sender.
#[derive(Debug, Clone)]
pub struct Claim {
    /// What to give back to [`Queue::complete`] or [`Queue::fail`].
    pub token: u64,
    /// The event and its captures.
    pub queued: Queued,
}

/// The queue.
#[derive(Debug)]
pub struct Queue {
    items: VecDeque<Item>,
    cap: usize,
    on_full: OnFull,
    ordered: bool,
    window: Duration,
    next: u64,
}

impl Queue {
    /// A queue of at most `cap` events; an event older than `window` when its
    /// turn comes is expired. `ordered`: the events of a stream go one at a time.
    #[must_use]
    pub fn new(cap: usize, on_full: OnFull, ordered: bool, window: Duration) -> Self {
        Self { items: VecDeque::new(), cap: cap.max(1), on_full, ordered, window, next: 0 }
    }

    /// Events held, in flight or waiting.
    #[must_use]
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Nothing held.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Events being sent.
    #[must_use]
    pub fn in_flight(&self) -> usize {
        self.items.iter().filter(|i| matches!(i.state, State::InFlight)).count()
    }

    /// Queues an event, applying `on_full` when the queue is full.
    pub fn push(&mut self, event: Arc<HookEvent>, groups: Arc<Vec<String>>, now: Instant) -> Pushed {
        let mut dropped = None;
        if self.items.len() >= self.cap {
            match self.on_full {
                OnFull::DropNew => return Pushed::Rejected,
                OnFull::DropOldest => match self.items.iter().position(|i| matches!(i.state, State::Waiting(_))) {
                    Some(at) => dropped = self.items.remove(at).map(|i| i.queued.event),
                    None => return Pushed::Rejected,
                },
            }
        }
        self.next += 1;
        let queued = Queued { event, groups, failed: 0, enqueued: now };
        self.items.push_back(Item { token: self.next, queued, state: State::Waiting(now) });
        dropped.map_or(Pushed::Queued, Pushed::DroppedOldest)
    }

    /// Removes the waiting events older than the window; returns them.
    pub fn expire(&mut self, now: Instant) -> Vec<Arc<HookEvent>> {
        let window = self.window;
        let mut gone = Vec::new();
        self.items.retain(|item| {
            let old =
                matches!(item.state, State::Waiting(_)) && now.saturating_duration_since(item.queued.enqueued) > window;
            if old {
                gone.push(item.queued.event.clone());
            }
            !old
        });
        gone
    }

    /// Hands out up to `limit` events that may go now, in queue order, and
    /// marks them in flight. With `ordered`, an event is not handed out while
    /// an earlier event of its stream is in flight or waiting for a retry.
    /// `together`: the events handed out in this call travel in one request,
    /// so consecutive events of one stream may share it (their order is the
    /// array's).
    pub fn claim(&mut self, now: Instant, limit: usize, together: bool) -> Vec<Claim> {
        let mut blocked: HashSet<Option<String>> = HashSet::new();
        let mut out = Vec::new();
        for item in &mut self.items {
            if out.len() >= limit {
                break;
            }
            let key = item.queued.event.stream.clone();
            if self.ordered && blocked.contains(&key) {
                continue;
            }
            match item.state {
                State::Waiting(at) if at <= now => {
                    item.state = State::InFlight;
                    if self.ordered && !together {
                        blocked.insert(key);
                    }
                    out.push(Claim { token: item.token, queued: item.queued.clone() });
                }
                _ => {
                    if self.ordered {
                        blocked.insert(key);
                    }
                }
            }
        }
        out
    }

    /// The delivery succeeded, or is given up: the event leaves.
    pub fn complete(&mut self, token: u64) -> Option<Queued> {
        let at = self.items.iter().position(|i| i.token == token)?;
        self.items.remove(at).map(|i| i.queued)
    }

    /// The attempt failed: the event waits until `not_before`, in its place.
    pub fn fail(&mut self, token: u64, not_before: Instant) -> Option<u32> {
        let item = self.items.iter_mut().find(|i| i.token == token)?;
        item.queued.failed += 1;
        item.state = State::Waiting(not_before);
        Some(item.queued.failed)
    }

    /// An attempt failed and `retries` further attempts are allowed: the event
    /// waits until the instant `not_before(failed so far)` gives, or, when the
    /// attempts are used, leaves. Returns whether it was given up on.
    pub fn retry_or_give_up(&mut self, token: u64, retries: u32, not_before: impl FnOnce(u32) -> Instant) -> bool {
        let Some(at) = self.items.iter().position(|i| i.token == token) else { return true };
        let failed = self.items.get(at).map_or(0, |i| i.queued.failed) + 1;
        if failed > retries {
            self.items.remove(at);
            return true;
        }
        let when = not_before(failed);
        self.fail(token, when);
        false
    }

    /// Gives back events that were claimed and not sent: they wait again, at once.
    pub fn release(&mut self, tokens: &[u64], now: Instant) {
        for item in self.items.iter_mut().filter(|i| tokens.contains(&i.token)) {
            item.state = State::Waiting(now);
        }
    }

    /// Takes out the events that are waiting (a flush); the ones being sent stay.
    pub fn drain_waiting(&mut self) -> Vec<Arc<HookEvent>> {
        let mut gone = Vec::new();
        self.items.retain(|item| {
            let waiting = matches!(item.state, State::Waiting(_));
            if waiting {
                gone.push(item.queued.event.clone());
            }
            !waiting
        });
        gone
    }

    /// Empties the queue; returns how many events were waiting and how many
    /// were in flight.
    pub fn clear(&mut self) -> (usize, usize) {
        let flying = self.in_flight();
        let total = self.items.len();
        self.items.clear();
        (total - flying, flying)
    }

    /// The next instant after `now` when something changes with no event
    /// arriving: a retry's turn, or an event's expiry.
    #[must_use]
    pub fn next_wake(&self, now: Instant) -> Option<Instant> {
        self.items
            .iter()
            .filter_map(|item| match item.state {
                State::Waiting(at) => Some([at, item.queued.enqueued + self.window + Duration::from_millis(1)]),
                State::InFlight => None,
            })
            .flatten()
            .filter(|at| *at > now)
            .min()
    }
}

#[cfg(test)]
#[path = "queue_tests.rs"]
mod tests;
