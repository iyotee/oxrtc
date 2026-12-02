//! How late a source's keyframes arrive, and the picture's hold that follows
//! (W8, D62).
//!
//! The owner's XM cameras send a keyframe 0.4 to 0.9 s after the picture
//! before it, every 6.4 s: the camera's encoder works on it, its link carries
//! it, and the pictures behind it come in one burst. The camera's own stall
//! reaches go2rtc and MediaMTX alike, but their viewers' browsers hold 300 to
//! 575 ms of picture (their sound's 128 ms packets make the browser's jitter
//! buffer deep) and hide it; oxrtc's send evenly, the browser holds 8 to 244
//! ms, and each stall is a freeze, and the frames behind it are dropped.
//!
//! So a session measures its source's keyframes. [`Lateness`] compares each
//! keyframe's arrival, against the source's own clock (the frame's time on
//! the hub's timeline), with the pictures that follow it within [`SETTLE`]: a
//! picture that comes on time after a keyframe that did not shows how late
//! the keyframe was, while a source that restarted (its clock anchored again,
//! every picture later by the same amount) shows none. The last
//! [`RECENT`] keyframes are kept, for [`MEMORY`] at most. While the latest of them
//! was late by more than [`THRESHOLD`] the session asks its browser, with the
//! `playout-delay` header extension, to hold the picture as long (at most
//! [`MAX_HOLD`], the owner's answer of 2026-12-01): the stall is absorbed
//! where it would have been a freeze. A source with no such keyframe
//! carries no extension, and its viewers' delay is what it was.
//!
//! The estimate costs a constant: one comparison per picture, and a queue of
//! [`RECENT`] measures.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// A keyframe later than this (against the pictures after it) is a stall the
/// session's picture is held for.
pub(crate) const THRESHOLD: Duration = Duration::from_millis(300);
/// The most a picture is held for a stall: the owner's answer of 2026-12-01
/// ("it may keep up to 0.5 s more").
pub(crate) const MAX_HOLD: Duration = Duration::from_millis(500);
/// The ceiling sent with a hold under lip sync: the browser's own default.
/// The browser then adds what the sound needs on top of the hold, as before.
pub(crate) const CEILING: Duration = Duration::from_secs(10);
/// How far after a keyframe (the source's clock) the pictures it is compared
/// with are looked for: the burst behind a stalled keyframe is over well
/// within it (0.9 s of stall at 25 pictures a second is 23 pictures).
const SETTLE: Duration = Duration::from_secs(2);
/// Keyframes kept: a hold ends after this many that were on time.
pub(crate) const RECENT: usize = 4;
/// A measure older than this is forgotten (a source with a group of a minute
/// is not held for its stall of an hour ago).
pub(crate) const MEMORY: Duration = Duration::from_secs(60);
/// A hold is a whole number of these: the browser is not asked to move for
/// a few milliseconds.
const STEP: Duration = Duration::from_millis(50);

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

/// One video track's keyframes' lateness and the hold it asks for.
#[derive(Debug)]
pub(crate) struct Lateness {
    clock_rate: u32,
    /// The first arrival read: arrivals are taken from it.
    origin: Option<Instant>,
    pending: Option<Pending>,
    /// The latest keyframes' lateness, oldest first, with their arrival.
    measured: VecDeque<(Instant, Duration)>,
    /// A hold was asked: from then on every picture carries the current one,
    /// zero included, so that the browser (which keeps the last it was sent)
    /// comes back down.
    announced: bool,
    highest: Duration,
    /// Keyframes found later than [`THRESHOLD`].
    pub(crate) late: u64,
}

impl Lateness {
    pub(crate) fn new(clock_rate: u32) -> Self {
        Self {
            clock_rate,
            origin: None,
            pending: None,
            measured: VecDeque::with_capacity(RECENT),
            announced: false,
            highest: Duration::ZERO,
            late: 0,
        }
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
        let lateness = p.lateness();
        if lateness > THRESHOLD {
            self.late = self.late.saturating_add(1);
        }
        if self.measured.len() >= RECENT {
            self.measured.pop_front();
        }
        self.measured.push_back((p.arrived, lateness));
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

    /// The hold to send with a picture written at `now`: how late the latest
    /// keyframes were, when it was over [`THRESHOLD`], at most [`MAX_HOLD`]
    /// and `most` (`Playout::stall_hold_max`);
    /// zero once they were on time again; `None` while none was late.
    pub(crate) fn hold(&mut self, now: Instant, most: Duration) -> Option<Duration> {
        let kept = self.measured.iter().filter(|(at, _)| now.saturating_duration_since(*at) <= MEMORY);
        let reading = self.pending.filter(|p| now.saturating_duration_since(p.arrived) <= MEMORY);
        let worst = kept.map(|(_, late)| *late).chain(reading.map(|p| p.lateness())).max().unwrap_or_default();
        let hold = if worst > THRESHOLD { quantised(worst.min(MAX_HOLD).min(most)) } else { Duration::ZERO };
        if !hold.is_zero() {
            self.announced = true;
            self.highest = self.highest.max(hold);
        }
        self.announced.then_some(hold)
    }

    /// The longest hold asked so far, for the session's last line.
    pub(crate) fn highest(&self) -> Duration {
        self.highest
    }
}

/// `hold` as a whole number of [`STEP`], rounded down.
fn quantised(hold: Duration) -> Duration {
    let step = STEP.as_millis();
    Duration::from_millis(u64::try_from(hold.as_millis() / step * step).unwrap_or(0))
}

#[cfg(test)]
#[path = "lateness_tests.rs"]
mod tests;
