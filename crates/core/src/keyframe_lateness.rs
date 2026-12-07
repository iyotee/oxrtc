//! How late a source's keyframes arrive (W8, D70).
//!
//! The owner's XM cameras send a keyframe 0.4 to 0.9 s after the picture
//! before it, every 6.4 s: the camera's encoder works on it, its link carries
//! it, and the pictures behind it come in one burst. [`KeyframeLateness`]
//! compares each keyframe's arrival, against the source's own clock (the
//! frame's time on the hub's timeline), with the pictures that follow it
//! within [`SETTLE`]: a picture that comes on time after a keyframe that did
//! not shows how late the keyframe was, while a source that restarted (its
//! clock anchored again, every picture later by the same amount) shows none.
//! The last [`RECENT`] keyframes are kept, for [`MEMORY`] at most.
//!
//! One estimate per source, however many read it: one comparison per picture
//! and a queue of [`RECENT`] measures. What to do about a late keyframe is
//! the reader's (the WebRTC session's picture hold).

use std::collections::VecDeque;
use std::time::Duration;

use tokio::time::Instant;

/// How far after a keyframe (the source's clock) the pictures it is compared
/// with are looked for: the burst behind a stalled keyframe is over well
/// within it (0.9 s of stall at 25 pictures a second is 23 pictures).
const SETTLE: Duration = Duration::from_secs(2);
/// Keyframes kept: a stall is forgotten after this many that were on time.
pub(crate) const RECENT: usize = 4;
/// A measure older than this is forgotten (a source with a group of a minute
/// is not read as stalling for its stall of an hour ago, nor one that stopped).
pub(crate) const MEMORY: Duration = Duration::from_secs(60);

/// A keyframe whose lateness is being read.
#[derive(Debug, Clone, Copy)]
struct Pending {
    /// Its time on the hub's timeline, in the track's clock.
    time: i64,
    /// Its arrival minus its time, in microseconds; and the least of that
    /// offset over it and the pictures read after it.
    offset: i128,
    least: i128,
    arrived: Instant,
}

impl Pending {
    fn lateness(&self) -> Duration {
        Duration::from_micros(u64::try_from(self.offset.saturating_sub(self.least)).unwrap_or(0))
    }
}

/// One video track's keyframes' lateness.
#[derive(Debug)]
pub(crate) struct KeyframeLateness {
    clock_rate: u32,
    /// The first arrival read: arrivals are taken from it.
    origin: Option<Instant>,
    pending: Option<Pending>,
    /// The latest keyframes' lateness, oldest first, with their arrival.
    measured: VecDeque<(Instant, Duration)>,
}

impl KeyframeLateness {
    pub(crate) fn new(clock_rate: u32) -> Self {
        Self { clock_rate, origin: None, pending: None, measured: VecDeque::with_capacity(RECENT) }
    }

    /// A picture of the track: its time (the hub's timeline), when it
    /// arrived, and whether it is a keyframe.
    pub(crate) fn saw(&mut self, pts: i64, received: Instant, keyframe: bool) {
        let offset = self.offset(pts, received);
        if keyframe {
            if self.pending.is_some_and(|p| pts <= p.time) {
                return;
            }
            self.finish();
            self.pending = Some(Pending { time: pts, offset, least: offset, arrived: received });
            return;
        }
        let settle = i64::try_from(SETTLE.as_secs().saturating_mul(u64::from(self.clock_rate))).unwrap_or(i64::MAX);
        match &mut self.pending {
            Some(p) if pts >= p.time && pts.saturating_sub(p.time) <= settle => p.least = p.least.min(offset),
            Some(p) if pts > p.time => self.finish(),
            _ => {}
        }
    }

    /// The keyframe being read is settled: kept among the latest.
    fn finish(&mut self) {
        let Some(p) = self.pending.take() else { return };
        if self.measured.len() >= RECENT {
            self.measured.pop_front();
        }
        self.measured.push_back((p.arrived, p.lateness()));
    }

    /// A picture's arrival minus its time, in microseconds.
    fn offset(&mut self, pts: i64, received: Instant) -> i128 {
        let origin = *self.origin.get_or_insert(received);
        let arrived = match received.checked_duration_since(origin) {
            Some(after) => i128::try_from(after.as_micros()).unwrap_or(i128::MAX),
            None => i128::try_from(origin.saturating_duration_since(received).as_micros()).map_or(i128::MIN, |m| -m),
        };
        let time = i128::from(pts).saturating_mul(1_000_000) / i128::from(self.clock_rate.max(1));
        arrived.saturating_sub(time)
    }

    /// How late the latest keyframes were at `now`: the latest of those still
    /// remembered, the one being read included. Zero with none.
    pub(crate) fn worst(&self, now: Instant) -> Duration {
        let fresh = |at: Instant| now.saturating_duration_since(at) <= MEMORY;
        let kept = self.measured.iter().filter(|(at, _)| fresh(*at)).map(|(_, late)| *late);
        let reading = self.pending.filter(|p| fresh(p.arrived)).map(|p| p.lateness());
        kept.chain(reading).max().unwrap_or_default()
    }
}

#[cfg(test)]
#[path = "keyframe_lateness_tests.rs"]
mod tests;
