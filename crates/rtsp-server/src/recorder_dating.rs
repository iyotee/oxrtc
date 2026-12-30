//! Where the first frame of each track of a publication over UDP is placed on
//! the hub's timeline (D12 anchors a track at the instant its first frame was
//! received).
//!
//! Dated by arrival alone, a track whose first frame leaves its encoder later
//! than another's (a picture behind a sound, FFmpeg's AAC priming, a camera's
//! lookahead) is placed that much later for the whole run: measured on FFmpeg
//! 8.0.1 publishing H.264 and AAC over loopback, 35 to 43 ms, on UDP and on
//! TCP alike, and a network adds its own. The publisher's sender reports say
//! what the sender's own clock read at an RTP timestamp, so two tracks that
//! both have one can be put at the distance their senders put them: the first
//! track dated keeps its arrival, and each later track is placed from it by
//! the difference of their capture times. A track with no sender report, or a
//! difference that no clock could have (more than ten seconds), keeps its
//! arrival.

use tokio::time::Instant;

use crate::udp::SenderInfo;

/// The farthest apart two tracks' first frames may be placed.
const MAX_OFFSET_SECS: f64 = 10.0;

/// The capture time of a frame as seconds of the sender's NTP clock, from the
/// sender report that maps RTP time to it.
fn capture(sender: &SenderInfo, rtp: u32, clock_rate: u32) -> f64 {
    let ntp = f64::from(sender.ntp_seconds) + f64::from(sender.ntp_fraction) / 4_294_967_296.0;
    // Signed distance in RTP units, across a wrap of the 32-bit timestamp.
    let ticks = f64::from(rtp.wrapping_sub(sender.rtp) as i32);
    ntp + ticks / f64::from(clock_rate.max(1))
}

/// The dating of one publication's tracks.
#[derive(Debug, Default)]
pub(crate) struct Dating {
    /// The first track dated by a sender report: its capture time and arrival.
    reference: Option<(f64, Instant)>,
    /// The tracks whose first frame has been dated, by position.
    done: Vec<bool>,
}

impl Dating {
    /// When the frame of the track at `position` was received, for a frame
    /// that came at `now`. Only the first frame of a track is moved: the
    /// timeline follows the sender's own steps from there.
    pub(crate) fn received(
        &mut self,
        position: usize,
        sender: Option<&SenderInfo>,
        rtp: u32,
        clock_rate: u32,
        now: Instant,
    ) -> Instant {
        if self.done.len() <= position {
            self.done.resize(position + 1, false);
        }
        let Some(done) = self.done.get_mut(position) else { return now };
        if std::mem::replace(done, true) {
            return now;
        }
        let Some(sender) = sender else { return now };
        let at = capture(sender, rtp, clock_rate);
        let Some((reference_at, reference_received)) = self.reference else {
            self.reference = Some((at, now));
            return now;
        };
        let offset = at - reference_at;
        if !(-MAX_OFFSET_SECS..=MAX_OFFSET_SECS).contains(&offset) {
            return now;
        }
        let placed = if offset >= 0.0 {
            reference_received.checked_add(std::time::Duration::from_secs_f64(offset))
        } else {
            reference_received.checked_sub(std::time::Duration::from_secs_f64(-offset))
        };
        // Never in the future: a frame is not received before it is.
        placed.map_or(now, |placed| placed.min(now))
    }
}

#[cfg(test)]
#[path = "recorder_dating_tests.rs"]
mod tests;
