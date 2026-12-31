//! The 33-bit times of a transport stream as one continuous clock.
//!
//! A PES carries its presentation and decode times on 33 bits of a 90 kHz
//! clock: they wrap every 26.5 hours, and a sender that restarts, splices or
//! loops its output makes them jump. Every stream of the program is read
//! against the same last time, so that a stream that starts just after the
//! wrap another one has not reached yet still lands on the same axis.

/// One turn of the 33-bit clock.
const WRAP: i64 = 1 << 33;

/// Where a jump of the clock puts the next time: 3000 ticks (a frame at 30 Hz)
/// after the latest time given, so that the first frame after it is not dated
/// like one before.
const JUMP_GAP: i64 = 3000;

/// A step farther than this (10 s at 90 kHz), forward or back, is a jump of the
/// clock and not the order of frames: a B-frame's time is never ten seconds
/// from its neighbours'.
pub(crate) const MAX_STEP: i64 = 900_000;

/// Raw 33-bit times to one continuous axis.
#[derive(Debug, Default)]
pub(crate) struct Clock {
    /// The last time read, unwrapped, before any shift.
    last: Option<i64>,
    /// The latest time given on the axis. The last time read is not it: a
    /// stream's sound is written behind its picture, and a jump closed from
    /// the sound would put the pictures after it before ones already given.
    high: i64,
    /// What is added to an unwrapped time so that a jump leaves the axis
    /// continuous.
    shift: i64,
    /// The next time is taken as the continuation of the last, whatever it
    /// says (the sender announced a discontinuity).
    rebase: bool,
    /// Jumps found.
    jumps: u64,
}

impl Clock {
    /// The next time on the axis, given as it was written.
    pub(crate) fn map(&mut self, raw: u64) -> i64 {
        let raw = i64::try_from(raw & (WRAP as u64 - 1)).unwrap_or(0);
        let Some(last) = self.last else {
            self.last = Some(raw);
            self.high = raw;
            return raw;
        };
        let mut time = raw + (last.div_euclid(WRAP)) * WRAP;
        if time - last > WRAP / 2 {
            time -= WRAP;
        } else if last - time > WRAP / 2 {
            time += WRAP;
        }
        let step = time - last;
        let announced = self.rebase && !(-90_000..=270_000).contains(&step);
        if announced || step.abs() > MAX_STEP {
            // The new time lands one frame period after the latest, not on it.
            self.shift = self.high.saturating_add(JUMP_GAP).saturating_sub(time);
            self.jumps += 1;
        }
        self.rebase = false;
        self.last = Some(time);
        let out = time + self.shift;
        self.high = self.high.max(out);
        out
    }

    /// The sender announced a discontinuity: the next time continues the last, unless it is where a continuous clock would be.
    pub(crate) fn rebase(&mut self) {
        self.rebase = true;
    }

    /// Jumps of the clock found so far.
    pub(crate) fn jumps(&self) -> u64 {
        self.jumps
    }
}

/// `ticks` of the 90 kHz clock in a clock of `rate` Hz, rounded.
pub(crate) fn to_rate(ticks: i64, rate: u32) -> i64 {
    let scaled = i128::from(ticks) * i128::from(rate);
    i64::try_from((scaled + if scaled < 0 { -45_000 } else { 45_000 }) / 90_000).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_wrap_and_streams_agree_across_the_wrap() {
        let mut c = Clock::default();
        let top = (1u64 << 33) - 100;
        assert_eq!(c.map(top), top as i64);
        // The audio stream's first time, after the wrap the video has not reached.
        assert_eq!(c.map(50), (1i64 << 33) + 50);
        assert_eq!(c.map(top + 10), top as i64 + 10);
        assert_eq!(c.jumps(), 0);
    }

    #[test]
    fn a_jump_is_closed_and_counted() {
        let mut c = Clock::default();
        assert_eq!(c.map(1_000_000), 1_000_000);
        assert_eq!(c.map(1_003_600), 1_003_600);
        // The sender restarts its clock.
        assert_eq!(c.map(5_000), 1_006_600);
        assert_eq!(c.map(8_600), 1_010_200);
        assert_eq!(c.jumps(), 1);
    }

    #[test]
    fn an_announced_discontinuity_continues_the_last_time() {
        let mut c = Clock::default();
        c.map(10_000);
        c.rebase();
        // 5.5 s on is not what a continuous clock does after a discontinuity.
        assert_eq!(c.map(510_000), 13_000);
        assert_eq!(c.map(513_600), 16_600);
        // A plausible step is believed, announced or not.
        c.rebase();
        assert_eq!(c.map(520_000), 23_000);
    }

    #[test]
    fn a_jump_lands_after_the_latest_time_not_the_last_read() {
        let mut c = Clock::default();
        assert_eq!(c.map(1_000_000), 1_000_000);
        // The sound is written behind the picture.
        assert_eq!(c.map(940_000), 940_000);
        assert_eq!(c.map(5_000), 1_003_000);
        assert_eq!(c.map(8_600), 1_006_600);
    }

    #[test]
    fn rates_round() {
        assert_eq!(to_rate(90_000, 48_000), 48_000);
        assert_eq!(to_rate(1, 8_000), 0);
        assert_eq!(to_rate(-90_000, 8_000), -8_000);
        assert_eq!(to_rate(1_920, 44_100), 941);
    }
}
