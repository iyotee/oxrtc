//! A small reorder buffer: frames that arrive out of order are put back in
//! order, within [`MAX_REORDER_FRAMES`] frames or [`MAX_REORDER_WAIT`], and
//! what is still missing after that is lost.
//!
//! It adds nothing when the sound arrives in order: a frame that continues the
//! one before it leaves at once. Only a gap holds it back, until the frame
//! that fills the gap arrives or the wait runs out, which is when a loss is
//! declared and made up for (packet-loss concealment). Bounded in frames and
//! in bytes whatever arrives.

use std::time::Duration;

use bytes::Bytes;
use tokio::time::Instant;

/// How many frames may wait behind a gap (the plan's "reorder up to 5").
pub const MAX_REORDER_FRAMES: usize = 5;
/// How long a gap is waited on (the plan's "100 ms").
pub const MAX_REORDER_WAIT: Duration = Duration::from_millis(100);
/// The most bytes the buffer holds before it lets go of its oldest.
pub const MAX_HELD_BYTES: usize = 128 * 1024;

/// A frame waiting its turn.
#[derive(Debug, Clone)]
pub struct Held {
    /// The frame's timestamp, in the input's clock.
    pub pts: i64,
    /// The payload.
    pub payload: Bytes,
    /// The frame's marker.
    pub marker: bool,
    /// When it arrived.
    pub arrived: Instant,
}

/// The buffer.
#[derive(Debug)]
pub struct Jitter {
    frames: Vec<Held>,
    bytes: usize,
    max_frames: usize,
    max_wait: Duration,
}

impl Jitter {
    /// A buffer that holds `max_frames` frames behind a gap for `max_wait`.
    #[must_use]
    pub fn new(max_frames: usize, max_wait: Duration) -> Self {
        Self { frames: Vec::new(), bytes: 0, max_frames, max_wait }
    }

    /// Frames held.
    #[must_use]
    pub fn len(&self) -> usize {
        self.frames.len()
    }

    /// Whether it holds none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    /// Bytes held.
    #[must_use]
    pub fn held_bytes(&self) -> usize {
        self.bytes
    }

    /// Puts a frame in its place by timestamp; `false` for one whose
    /// timestamp is already held (a duplicate), which is not kept.
    pub fn insert(&mut self, frame: Held) -> bool {
        let at = self.frames.partition_point(|held| held.pts < frame.pts);
        if self.frames.get(at).is_some_and(|held| held.pts == frame.pts) {
            return false;
        }
        self.bytes += frame.payload.len();
        self.frames.insert(at, frame);
        true
    }

    /// The oldest arrival: when the wait for a missing frame began.
    fn waiting_since(&self) -> Option<Instant> {
        self.frames.iter().map(|held| held.arrived).min()
    }

    /// The next frame in order, if it may leave: it continues the sound
    /// (`pts` at most `tolerance` past `expected`, or no sound yet), or a gap
    /// has been waited on long enough, or too much waits behind it.
    pub fn release(&mut self, expected: Option<i64>, tolerance: i64, now: Instant) -> Option<Held> {
        let head = self.frames.first()?;
        let continues = expected.is_none_or(|expected| head.pts <= expected.saturating_add(tolerance));
        let overdue = self.waiting_since().is_some_and(|since| now.saturating_duration_since(since) >= self.max_wait);
        if !(continues || overdue || self.frames.len() > self.max_frames || self.bytes > MAX_HELD_BYTES) {
            return None;
        }
        let held = self.frames.remove(0);
        self.bytes -= held.payload.len();
        Some(held)
    }

    /// When the head stops waiting for a missing frame: `None` when nothing
    /// waits (the buffer is empty) or the head can leave now.
    #[must_use]
    pub fn deadline(&self, expected: Option<i64>, tolerance: i64) -> Option<Instant> {
        let head = self.frames.first()?;
        if expected.is_none_or(|expected| head.pts <= expected.saturating_add(tolerance)) {
            return None;
        }
        self.waiting_since().map(|since| since + self.max_wait)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(pts: i64, now: Instant) -> Held {
        Held { pts, payload: Bytes::from_static(&[0; 4]), marker: false, arrived: now }
    }

    #[tokio::test(start_paused = true)]
    async fn in_order_frames_leave_at_once() {
        let now = Instant::now();
        let mut jitter = Jitter::new(5, MAX_REORDER_WAIT);
        assert!(jitter.insert(frame(0, now)));
        assert_eq!(jitter.release(None, 4, now).map(|h| h.pts), Some(0));
        assert!(jitter.insert(frame(160, now)));
        assert_eq!(jitter.release(Some(160), 4, now).map(|h| h.pts), Some(160));
        assert!(jitter.is_empty());
        assert_eq!(jitter.held_bytes(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn a_late_frame_is_put_back_in_its_place() {
        let now = Instant::now();
        let mut jitter = Jitter::new(5, MAX_REORDER_WAIT);
        jitter.insert(frame(320, now));
        assert!(jitter.release(Some(160), 4, now).is_none(), "a gap holds it back");
        assert_eq!(jitter.deadline(Some(160), 4), Some(now + MAX_REORDER_WAIT));
        jitter.insert(frame(160, now));
        assert_eq!(jitter.release(Some(160), 4, now).map(|h| h.pts), Some(160));
        assert_eq!(jitter.release(Some(320), 4, now).map(|h| h.pts), Some(320));
    }

    #[tokio::test(start_paused = true)]
    async fn a_loss_is_declared_after_the_wait_or_too_many_frames() {
        let now = Instant::now();
        let mut jitter = Jitter::new(2, MAX_REORDER_WAIT);
        jitter.insert(frame(480, now));
        assert!(jitter.release(Some(160), 4, now).is_none());
        let later = now + MAX_REORDER_WAIT;
        assert_eq!(jitter.release(Some(160), 4, later).map(|h| h.pts), Some(480));
        // Three frames behind the gap are more than two: the first leaves.
        for pts in [480, 640, 800] {
            jitter.insert(frame(pts, now));
        }
        assert_eq!(jitter.release(Some(160), 4, now).map(|h| h.pts), Some(480));
    }

    #[tokio::test(start_paused = true)]
    async fn a_duplicate_is_not_kept_and_bytes_are_bounded() {
        let now = Instant::now();
        let mut jitter = Jitter::new(1000, MAX_REORDER_WAIT);
        assert!(jitter.insert(frame(10, now)));
        assert!(!jitter.insert(frame(10, now)));
        assert_eq!(jitter.len(), 1);
        let big = |pts| Held { pts, payload: Bytes::from(vec![0; 40 * 1024]), marker: false, arrived: now };
        for k in 0..4 {
            jitter.insert(big(1000 + k));
        }
        assert!(jitter.held_bytes() > MAX_HELD_BYTES);
        assert!(jitter.release(Some(0), 4, now).is_some(), "past the byte bound the oldest leaves");
    }
}
