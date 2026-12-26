//! The picture's hold for a source whose keyframes come late (W8, D70).
//!
//! The owner's XM cameras send a keyframe 0.4 to 0.9 s after the picture
//! before it, every 6.4 s, and the pictures behind it come in one burst. The
//! camera's own stall reaches go2rtc and MediaMTX alike, but their viewers'
//! browsers hold 300 to 575 ms of picture (their sound's 128 ms packets make
//! the browser's jitter buffer deep) and hide it; oxrtc's send evenly, the
//! browser holds 8 to 244 ms, and each stall is a freeze, and the frames
//! behind it are dropped.
//!
//! So the hub measures its sources' keyframes, once per source
//! (`oxrtc_core::Subscription::keyframe_lateness`: a transcode reads the
//! camera's, whose late keyframe is rarely a keyframe of its own), and
//! [`Hold`] is what one session asks of its browser: while the latest
//! keyframes were late by more than [`THRESHOLD`], with the `playout-delay`
//! header extension, to hold the picture as long (at most [`MAX_HOLD`], the
//! owner's answer of 2026-12-01): the stall is absorbed where it would have
//! been a freeze. A source with no such keyframe carries no extension, and
//! its viewers' delay is what it was.

use std::time::Duration;

/// A keyframe later than this (against the pictures after it) is a stall the
/// session's picture is held for.
pub(crate) const THRESHOLD: Duration = Duration::from_millis(300);
/// The most a picture is held for a stall: the owner's answer of 2026-12-01
/// ("it may keep up to 0.5 s more").
pub(crate) const MAX_HOLD: Duration = Duration::from_millis(500);
/// The ceiling sent with a hold under lip sync: the browser's own default.
/// The browser then adds what the sound needs on top of the hold, as before.
pub(crate) const CEILING: Duration = Duration::from_secs(10);
/// A hold is a whole number of these: the browser is not asked to move for
/// a few milliseconds.
const STEP: Duration = Duration::from_millis(50);

/// One session's hold.
#[derive(Debug, Default)]
pub(crate) struct Hold {
    /// How late the source's latest keyframes were, as last read.
    lateness: Duration,
    /// A hold was asked: from then on every picture carries the current one,
    /// zero included, so that the browser (which keeps the last it was sent)
    /// comes back down.
    announced: bool,
    highest: Duration,
    /// The latest a keyframe was read, for the session's last line.
    latest: Duration,
}

impl Hold {
    /// What the source says now of its latest keyframes.
    pub(crate) fn read(&mut self, lateness: Duration) {
        self.lateness = lateness;
        self.latest = self.latest.max(lateness);
    }

    /// The hold to send with a picture: how late the latest keyframes were,
    /// when it was over [`THRESHOLD`], at most [`MAX_HOLD`] and `most`
    /// (`Playout::stall_hold_max`); zero once they were on time again;
    /// `None` while none was late.
    pub(crate) fn next(&mut self, most: Duration) -> Option<Duration> {
        let late = self.lateness;
        let hold = if late > THRESHOLD { quantised(late.min(MAX_HOLD).min(most)) } else { Duration::ZERO };
        if !hold.is_zero() {
            self.announced = true;
            self.highest = self.highest.max(hold);
        }
        self.announced.then_some(hold)
    }

    /// The longest hold asked so far.
    pub(crate) fn highest(&self) -> Duration {
        self.highest
    }

    /// The latest a keyframe of the source was read.
    pub(crate) fn latest_keyframe(&self) -> Duration {
        self.latest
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
