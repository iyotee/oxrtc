//! Timestamps of the frames of an audio track whose packets hold several
//! frames, or whose frame does not last a whole number of clock ticks.
//!
//! The first frame of a packet is dated by the RTP timestamp; the next ones
//! are dated by the samples before them, as an exact rational of the clock
//! (1152 samples at 44.1 kHz on a 90 kHz clock are 2351.02 ticks: a rounded
//! sum drifts by a frame in a day, a count of samples does not). A timestamp
//! within [`TOLERANCE`] ticks of where the count says the frame is, which is
//! what a sender that rounds each packet's own date writes, keeps the count's
//! date, so the frames stay evenly spaced; any other timestamp (a gap, a
//! sender with another clock) starts the count again from it.

use oxrtc_codec::mpa::ticks;

/// How far a timestamp may be from the count's date and still be the count's.
pub(super) const TOLERANCE: i64 = 2;

/// The date of the frame after the last one, kept as a count of samples.
#[derive(Debug, Default)]
pub(super) struct SampleClock {
    anchor: i64,
    samples: u64,
    rate: u32,
    seen: bool,
}

impl SampleClock {
    /// The timestamp of the next frame of `samples` samples at `rate` Hz on a
    /// `clock`-Hz clock. `packet` is the RTP timestamp when this frame is the
    /// first of its packet, `None` for the frames after it.
    pub fn stamp(&mut self, packet: Option<i64>, samples: u32, rate: u32, clock: u32) -> i64 {
        let expected = self.expected(clock);
        let pts = match packet {
            Some(ts) if !self.seen || self.rate != rate || (ts - expected).abs() > TOLERANCE => {
                self.anchor = ts;
                self.samples = 0;
                ts
            }
            _ => expected,
        };
        self.seen = true;
        self.rate = rate;
        self.samples = self.samples.saturating_add(u64::from(samples));
        pts
    }

    fn expected(&self, clock: u32) -> i64 {
        let done = ticks(self.samples, 1, self.rate.max(1), clock);
        self.anchor.saturating_add(i64::try_from(done).unwrap_or(i64::MAX))
    }

    /// Starts over: the next frame is dated by its packet.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_day_of_frames_does_not_drift() {
        let mut clock = SampleClock::default();
        let frames: i64 = 86_400 * 44_100 / 1152;
        let mut last = 0;
        for n in 0..frames {
            last = clock.stamp(if n == 0 { Some(0) } else { None }, 1152, 44_100, 90_000);
        }
        let exact = (frames - 1) * 1152 * 90_000 / 44_100;
        assert_eq!(last, exact);
    }

    #[test]
    fn a_rounded_sender_date_keeps_the_even_spacing() {
        let mut clock = SampleClock::default();
        let a = clock.stamp(Some(1000), 1152, 44_100, 90_000);
        let b = clock.stamp(Some(1000 + 2351), 1152, 44_100, 90_000);
        let c = clock.stamp(Some(1000 + 4702), 1152, 44_100, 90_000);
        assert_eq!((a, b, c), (1000, 1000 + 2351, 1000 + 4702));
    }

    #[test]
    fn a_gap_starts_the_count_again() {
        let mut clock = SampleClock::default();
        clock.stamp(Some(0), 1536, 48_000, 48_000);
        assert_eq!(clock.stamp(Some(10_000), 1536, 48_000, 48_000), 10_000);
        assert_eq!(clock.stamp(None, 1536, 48_000, 48_000), 11_536);
    }

    #[test]
    fn a_new_sample_rate_starts_the_count_again() {
        let mut clock = SampleClock::default();
        clock.stamp(Some(0), 1152, 44_100, 90_000);
        assert_eq!(clock.stamp(Some(2352), 1152, 48_000, 90_000), 2352);
    }
}
