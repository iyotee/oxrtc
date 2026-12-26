//! When a pulled session asks its peer for a picture it can start from
//! (F29 WP2), with no socket and no clock of its own.
//!
//! What the references do, measured on the binaries on 2026-12-01 and read in
//! their sources: go2rtc sends no `PLI` on a pull (`pkg/webrtc/conn.go` sends
//! one only for a passive producer), so a camera with a long keyframe interval
//! gives it pictures that cannot be decoded until the next one; MediaMTX sends
//! one every 2 s from the start of reading, the first after 2 s
//! (`inbound_track.go`, `keyFrameInterval`). Here:
//!
//! - the first request leaves as soon as the session can name the peer's
//!   stream (a `PLI` carries the sender's SSRC, known from its first packet);
//! - while no picture has started the request is repeated every second for
//!   [`FAST_ATTEMPTS`] attempts, then every [`SLOW_RETRY`]: a peer that does
//!   not answer is not hammered, one that was slow is still asked;
//! - from the third attempt on every other request is a `FIR` where the answer
//!   negotiated `ccm fir` (a sender that ignores `PLI` often honours it);
//! - a break in the sequence after the picture started (a loss `NACK` could
//!   not repair) asks again at once, and a consumer's own request
//!   ([`oxrtc_core::KeyframeRequests`]) the same;
//! - never more than two requests a second for one line, whatever the peer or
//!   the consumers do ([`MIN_GAP`]).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use str0m::media::{KeyframeRequestKind, Mid};

/// The least time between two requests on one line: a storm of breaks or of
/// consumers is at most two requests a second.
pub(crate) const MIN_GAP: Duration = Duration::from_millis(500);
/// How often a picture that has not started is asked for again, at first.
pub(crate) const FAST_RETRY: Duration = Duration::from_secs(1);
/// Requests at [`FAST_RETRY`] before the pace drops to [`SLOW_RETRY`].
pub(crate) const FAST_ATTEMPTS: u32 = 5;
/// How often a peer that never answered is asked, after [`FAST_ATTEMPTS`].
pub(crate) const SLOW_RETRY: Duration = Duration::from_secs(3);
/// When the line has no stream yet (no packet seen), how soon to look again.
pub(crate) const NO_STREAM_RETRY: Duration = Duration::from_millis(50);

#[derive(Default)]
struct Ask {
    /// When the next request is due; `None` when no picture is wanted.
    due: Option<Instant>,
    last: Option<Instant>,
    attempts: u32,
}

/// The request schedule of every video line of a session.
#[derive(Default)]
pub(crate) struct Keyframes {
    lines: HashMap<Mid, Ask>,
}

impl Keyframes {
    /// A picture is wanted on `mid` (the session connected, a break, a
    /// consumer's request). A line already waiting keeps its place: asking
    /// again and again does not restart its back-off.
    pub(crate) fn want(&mut self, mid: Mid, now: Instant) {
        let ask = self.lines.entry(mid).or_default();
        if ask.due.is_some() {
            return;
        }
        ask.attempts = 0;
        ask.due = Some(ask.last.map_or(now, |last| now.max(last + MIN_GAP)));
    }

    /// A consumer asked: sooner than the schedule says, within the rate bound.
    pub(crate) fn hurry(&mut self, mid: Mid, now: Instant) {
        let ask = self.lines.entry(mid).or_default();
        let soonest = ask.last.map_or(now, |last| now.max(last + MIN_GAP));
        match ask.due {
            Some(due) => ask.due = Some(due.min(soonest)),
            None => {
                ask.attempts = 0;
                ask.due = Some(soonest);
            }
        }
    }

    /// A picture started on `mid`: nothing more to ask.
    pub(crate) fn done(&mut self, mid: Mid) {
        if let Some(ask) = self.lines.get_mut(&mid) {
            ask.due = None;
            ask.attempts = 0;
        }
    }

    /// Whether a request for `mid` is due now, and which kind: the attempt is
    /// counted and the next one scheduled.
    pub(crate) fn take(&mut self, mid: Mid, now: Instant, fir_possible: bool) -> Option<KeyframeRequestKind> {
        let ask = self.lines.get_mut(&mid)?;
        if ask.due.is_none_or(|due| now < due) {
            return None;
        }
        ask.attempts = ask.attempts.saturating_add(1);
        ask.last = Some(now);
        let retry = if ask.attempts < FAST_ATTEMPTS { FAST_RETRY } else { SLOW_RETRY };
        ask.due = Some(now + retry);
        let fir = fir_possible && ask.attempts >= 3 && ask.attempts % 2 == 1;
        Some(if fir { KeyframeRequestKind::Fir } else { KeyframeRequestKind::Pli })
    }

    /// The request could not be made (the peer's stream is not known yet):
    /// not counted, tried again shortly.
    pub(crate) fn unsent(&mut self, mid: Mid, now: Instant) {
        if let Some(ask) = self.lines.get_mut(&mid) {
            ask.attempts = ask.attempts.saturating_sub(1);
            ask.last = None;
            ask.due = Some(now + NO_STREAM_RETRY);
        }
    }

    /// The soonest request due on any line.
    pub(crate) fn next_due(&self) -> Option<Instant> {
        self.lines.values().filter_map(|ask| ask.due).min()
    }
}

#[cfg(test)]
#[path = "keyframe_tests.rs"]
mod tests;
