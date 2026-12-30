//! FLV timestamps: 24 bits and an extended byte, milliseconds, the decode
//! time. They wrap at 2^32 ms (49.7 days), the two tracks are interleaved a
//! little out of order, and a publisher that restarts its clock sends 0 again.
//! This turns them into one steadily increasing line of milliseconds.

/// The decode times of one stream.
#[derive(Debug, Clone)]
pub(crate) struct Timeline {
    /// The last raw timestamp, to take the difference against.
    last_raw: Option<u32>,
    /// Where the last tag sits on the line.
    at: i64,
    /// The furthest the line has been.
    high: i64,
    /// How far back a timestamp may go and still be a reordering.
    reorder: i64,
}

impl Timeline {
    pub(crate) fn new(reorder_ms: u32) -> Self {
        Self { last_raw: None, at: 0, high: 0, reorder: i64::from(reorder_ms) }
    }

    /// Puts a tag on the line. The first tag keeps its own timestamp (an FLV
    /// that starts at 10 s starts at 10 s: ffprobe says so too); the next
    /// ones move by the difference modulo 2^32, which crosses the wrap. A
    /// step back by more than the reordering allowance, or to under zero, is
    /// the publisher's clock restarting: the line goes on from the furthest
    /// point it reached. The second value says that happened.
    pub(crate) fn place(&mut self, raw: u32) -> (i64, bool) {
        let Some(last) = self.last_raw.replace(raw) else {
            self.at = i64::from(raw);
            self.high = self.at;
            return (self.at, false);
        };
        let step = i64::from(raw.wrapping_sub(last) as i32);
        let next = self.at + step;
        let reset = step < -self.reorder || next < 0;
        self.at = if reset { self.high } else { next };
        self.high = self.high.max(self.at);
        (self.at, reset)
    }
}

/// `milliseconds` in units of a clock of `clock_rate` Hz, never negative.
pub(crate) fn to_clock(milliseconds: i64, clock_rate: u32) -> i64 {
    // At most 2^32 ms plus a composition time, times at most 2^32 Hz: it fits.
    milliseconds.max(0).saturating_mul(i64::from(clock_rate)) / 1000
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_tag_keeps_its_timestamp_and_the_line_follows() {
        let mut line = Timeline::new(3000);
        assert_eq!(line.place(10_000), (10_000, false));
        assert_eq!(line.place(10_040), (10_040, false));
        // The other track, a little behind.
        assert_eq!(line.place(10_020), (10_020, false));
        assert_eq!(line.place(10_080), (10_080, false));
    }

    #[test]
    fn the_wrap_at_2_pow_32_goes_on() {
        let mut line = Timeline::new(3000);
        let top = u32::MAX - 20;
        assert_eq!(line.place(top), (i64::from(top), false));
        assert_eq!(line.place(top + 15), (i64::from(top) + 15, false));
        let (after, reset) = line.place(19);
        assert!(!reset);
        assert_eq!(after, i64::from(u32::MAX) + 20);
        assert_eq!(line.place(59).0, i64::from(u32::MAX) + 60);
    }

    #[test]
    fn a_clock_that_restarts_continues_from_the_furthest_point() {
        let mut line = Timeline::new(3000);
        line.place(100_000);
        line.place(100_040);
        let (at, reset) = line.place(0);
        assert!(reset);
        assert_eq!(at, 100_040);
        assert_eq!(line.place(40), (100_080, false));
    }

    #[test]
    fn a_step_back_to_under_zero_is_a_restart_not_a_negative_time() {
        let mut line = Timeline::new(3000);
        line.place(5);
        let (at, reset) = line.place(u32::MAX - 10); // 16 ms before the first tag
        assert!(reset);
        assert!(at >= 0);
    }

    #[test]
    fn the_clock_conversion_rounds_down_and_never_goes_negative() {
        assert_eq!(to_clock(1000, 90_000), 90_000);
        assert_eq!(to_clock(23, 44_100), 1014);
        assert_eq!(to_clock(-5, 90_000), 0);
        assert_eq!(to_clock(i64::MAX, u32::MAX), i64::MAX / 1000);
    }
}
