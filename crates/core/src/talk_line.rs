//! The line between a sound source and a speaker's session: bounded in bytes
//! and in age as a consumer's queue is ([`crate::queue`]), and its sender
//! never waits.
//!
//! A line that falls behind (a camera that stops reading its backchannel, a
//! TCP connection that backs up) loses its OLDEST frames, which it counts:
//! sound that is late is worth less than sound that is current, and a sender
//! (a browser's microphone, an FFmpeg) must never be held by a camera.

use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::sync::{Notify, watch};
use tokio::time::Instant;

use crate::queue::{ITEM_OVERHEAD, QueueBudget};
use crate::stream::ConsumerStats;
use crate::talk::{TalkError, TalkFrame, TalkSendError};

struct Item {
    frame: TalkFrame,
    at: Instant,
    cost: usize,
}

#[derive(Default)]
struct State {
    items: VecDeque<Item>,
    bytes: usize,
    /// The sending end is gone or closed it.
    closed: bool,
}

struct Shared {
    state: Mutex<State>,
    notify: Notify,
    budget: QueueBudget,
    counters: Arc<ConsumerStats>,
    /// Why the receiving end (the speaker's session) ended, once it did.
    end: watch::Sender<Option<TalkError>>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn ended(&self) -> Option<TalkError> {
        self.end.borrow().clone()
    }

    fn end(&self, error: TalkError) {
        self.end.send_if_modified(|current| {
            let first = current.is_none();
            if first {
                *current = Some(error);
            }
            first
        });
        // A sender waiting on nothing, a receiver parked on its queue.
        self.notify.notify_one();
    }

    fn count_dropped(&self, dropped: u64) {
        if dropped > 0 {
            self.counters.dropped.fetch_add(dropped, Ordering::Relaxed);
        }
    }
}

/// What a line holds and has carried.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LineStats {
    /// Frames accepted by [`TalkLine::send`].
    pub frames: u64,
    /// Payload bytes accepted.
    pub bytes: u64,
    /// Frames lost to the bound (bytes or age).
    pub dropped: u64,
    /// Frames queued now.
    pub queued_frames: usize,
    /// Bytes queued now, each frame's bookkeeping counted.
    pub queued_bytes: usize,
}

/// The sending end of an open line. Dropping it closes the line: the speaker's
/// session reads what is queued, then ends.
pub struct TalkLine {
    shared: Arc<Shared>,
}

/// The receiving end, kept by the speaker's session: it drains the line into
/// the protocol. Dropping it (or [`Self::end`]) ends the line for its sender.
pub struct TalkReceiver {
    shared: Arc<Shared>,
}

impl std::fmt::Debug for TalkLine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TalkLine").field("stats", &self.stats()).finish()
    }
}

impl std::fmt::Debug for TalkReceiver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TalkReceiver").finish_non_exhaustive()
    }
}

impl TalkLine {
    /// A line bounded by `budget` (a talker's own tests; a talker opening a
    /// line makes it with [`crate::talk::TalkOpen::line`]).
    pub fn channel(budget: QueueBudget) -> (Self, TalkReceiver) {
        Self::channel_counted(budget, Arc::new(ConsumerStats::default()))
    }

    pub(crate) fn channel_counted(budget: QueueBudget, counters: Arc<ConsumerStats>) -> (Self, TalkReceiver) {
        let (end, _) = watch::channel(None);
        let shared =
            Arc::new(Shared { state: Mutex::new(State::default()), notify: Notify::new(), budget, counters, end });
        (Self { shared: shared.clone() }, TalkReceiver { shared })
    }

    /// Queues a frame, making room first by dropping the oldest ones that
    /// no longer fit the bound in bytes or have waited past the bound in age.
    /// Never blocks.
    pub fn send(&self, frame: TalkFrame) -> Result<(), TalkSendError> {
        let shared = &*self.shared;
        if let Some(error) = shared.ended() {
            return Err(TalkSendError::Ended(error));
        }
        if frame.payload.is_empty() {
            return Err(TalkSendError::Empty);
        }
        let cost = frame.payload.len().saturating_add(ITEM_OVERHEAD);
        if cost > shared.budget.max_bytes {
            return Err(TalkSendError::TooLarge { size: cost, limit: shared.budget.max_bytes });
        }
        let now = Instant::now();
        let payload_len = frame.payload.len() as u64;
        let dropped = {
            let mut state = shared.lock();
            if state.closed {
                return Err(TalkSendError::Ended(TalkError::Stopped));
            }
            let mut dropped = 0u64;
            while let Some(front) = state.items.front() {
                let over = state.bytes.saturating_add(cost) > shared.budget.max_bytes
                    || now.saturating_duration_since(front.at) > shared.budget.max_age;
                if !over {
                    break;
                }
                if let Some(old) = state.items.pop_front() {
                    state.bytes = state.bytes.saturating_sub(old.cost);
                    dropped += 1;
                }
            }
            state.bytes = state.bytes.saturating_add(cost);
            state.items.push_back(Item { frame, at: now, cost });
            dropped
        };
        shared.counters.frames.fetch_add(1, Ordering::Relaxed);
        shared.counters.bytes.fetch_add(payload_len, Ordering::Relaxed);
        shared.count_dropped(dropped);
        shared.notify.notify_one();
        Ok(())
    }

    /// What the line holds and has carried.
    pub fn stats(&self) -> LineStats {
        let state = self.shared.lock();
        LineStats {
            frames: self.shared.counters.frames.load(Ordering::Relaxed),
            bytes: self.shared.counters.bytes.load(Ordering::Relaxed),
            dropped: self.shared.counters.dropped.load(Ordering::Relaxed),
            queued_frames: state.items.len(),
            queued_bytes: state.bytes,
        }
    }

    /// Why the speaker's session ended, if it did.
    pub fn end_reason(&self) -> Option<TalkError> {
        self.shared.ended()
    }

    /// Resolves, with the reason, when the speaker's session ends (the camera
    /// closed it, its connection broke, the talker gave up).
    pub async fn ended(&self) -> TalkError {
        let mut end = self.shared.end.subscribe();
        match end.wait_for(Option::is_some).await {
            Ok(reason) => reason.clone().unwrap_or(TalkError::Stopped),
            Err(_) => TalkError::Stopped,
        }
    }

    /// Closes the line: the session reads what is queued, then ends.
    pub fn close(&self) {
        self.shared.lock().closed = true;
        self.shared.notify.notify_one();
    }
}

impl Drop for TalkLine {
    fn drop(&mut self) {
        self.close();
    }
}

impl TalkReceiver {
    /// The next frame, in order, or `None` once the line is closed and
    /// drained (or ended). A frame that waited past the line's age bound is
    /// dropped and counted rather than sent late. Cancel-safe.
    pub async fn recv(&self) -> Option<TalkFrame> {
        loop {
            {
                let shared = &*self.shared;
                let mut state = shared.lock();
                let now = Instant::now();
                let mut stale = 0u64;
                while let Some(front) = state.items.front() {
                    if now.saturating_duration_since(front.at) <= shared.budget.max_age {
                        break;
                    }
                    if let Some(old) = state.items.pop_front() {
                        state.bytes = state.bytes.saturating_sub(old.cost);
                        stale += 1;
                    }
                }
                shared.count_dropped(stale);
                if let Some(item) = state.items.pop_front() {
                    state.bytes = state.bytes.saturating_sub(item.cost);
                    return Some(item.frame);
                }
                if state.closed || shared.ended().is_some() {
                    return None;
                }
            }
            self.shared.notify.notified().await;
        }
    }

    /// Ends the line for its sender with `error` (the first reason is kept).
    pub fn end(&self, error: TalkError) {
        self.shared.end(error);
    }

    /// Whether the sender closed the line and everything it sent was read.
    pub fn is_drained(&self) -> bool {
        let state = self.shared.lock();
        state.closed && state.items.is_empty()
    }
}

impl Drop for TalkReceiver {
    fn drop(&mut self) {
        self.shared.end(TalkError::Stopped);
    }
}
