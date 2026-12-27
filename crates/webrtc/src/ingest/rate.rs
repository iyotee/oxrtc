//! The rate a publisher may send at: a bucket of bytes that refills at
//! `webrtc.publish_max_mbps`, and the time the publisher has stayed over it.

use std::time::{Duration, Instant};

use super::limits::OVER_RATE_GRACE;

/// The least a bucket holds, in bytes: a keyframe of a small picture must
/// fit whatever the rate is set to.
const MIN_BURST: f64 = 256.0 * 1024.0;

/// What the rate check decided for a unit of media.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// Within the rate.
    Taken,
    /// Over it: dropped, and counted.
    Dropped,
    /// Over it for longer than [`OVER_RATE_GRACE`]: the session ends.
    Cut,
}

/// A publisher's byte budget.
#[derive(Debug)]
pub(crate) struct Rate {
    /// Bytes a second; none: no limit.
    per_second: Option<f64>,
    burst: f64,
    credit: f64,
    at: Option<Instant>,
    over_since: Option<Instant>,
    /// Units dropped for the rate.
    pub(crate) dropped: u64,
}

impl Rate {
    /// A budget of `mbps` megabits a second (0: no limit). The bucket holds
    /// a second of it, at least [`MIN_BURST`].
    pub(crate) fn new(mbps: u32) -> Self {
        let per_second = (mbps > 0).then(|| f64::from(mbps) * 125_000.0);
        let burst = per_second.map_or(MIN_BURST, |rate| rate.max(MIN_BURST));
        Self { per_second, burst, credit: burst, at: None, over_since: None, dropped: 0 }
    }

    /// Takes `bytes` at `now`.
    pub(crate) fn take(&mut self, now: Instant, bytes: usize) -> Verdict {
        let Some(rate) = self.per_second else { return Verdict::Taken };
        if let Some(before) = self.at {
            let elapsed = now.saturating_duration_since(before).min(Duration::from_secs(3600));
            self.credit = (self.credit + elapsed.as_secs_f64() * rate).min(self.burst);
        }
        self.at = Some(now);
        let size = bytes as f64;
        if self.credit >= size {
            self.credit -= size;
            // Back inside the rate for a while: the time over starts again.
            if self.credit > self.burst / 2.0 {
                self.over_since = None;
            }
            return Verdict::Taken;
        }
        self.dropped = self.dropped.saturating_add(1);
        let since = *self.over_since.get_or_insert(now);
        if now.saturating_duration_since(since) >= OVER_RATE_GRACE { Verdict::Cut } else { Verdict::Dropped }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_limit_takes_everything() {
        let mut rate = Rate::new(0);
        let now = Instant::now();
        for _ in 0..1000 {
            assert_eq!(rate.take(now, 10 << 20), Verdict::Taken);
        }
        assert_eq!(rate.dropped, 0);
    }

    #[test]
    fn a_burst_beyond_the_bucket_is_dropped_and_counted_and_the_bucket_refills() {
        let mut rate = Rate::new(8); // 1 MB/s: the bucket holds 1 MB
        let t0 = Instant::now();
        assert_eq!(rate.take(t0, 900_000), Verdict::Taken);
        assert_eq!(rate.take(t0, 200_000), Verdict::Dropped);
        assert_eq!(rate.dropped, 1);
        // Half a second later 500 kB came back: 100 kB left plus 500 kB.
        assert_eq!(rate.take(t0 + Duration::from_millis(500), 200_000), Verdict::Taken);
    }

    #[test]
    fn staying_over_the_rate_for_the_grace_ends_the_session_and_a_good_moment_resets_it() {
        let mut rate = Rate::new(8);
        let t0 = Instant::now();
        assert_eq!(rate.take(t0, 1_000_000), Verdict::Taken);
        assert_eq!(rate.take(t0, 1_000_000), Verdict::Dropped);
        assert_eq!(rate.take(t0 + Duration::from_secs(4), 1_100_000), Verdict::Dropped);
        // 4 s of refill is a full bucket; 1.1 MB does not fit in 1 MB, still over, and 5 s have passed.
        assert_eq!(rate.take(t0 + Duration::from_secs(5), 1_100_000), Verdict::Cut);
        // A publisher that paused: the bucket is full, the clock of its excess starts again.
        let mut rate = Rate::new(8);
        assert_eq!(rate.take(t0, 1_000_000), Verdict::Taken);
        assert_eq!(rate.take(t0, 500_000), Verdict::Dropped);
        assert_eq!(rate.take(t0 + Duration::from_secs(2), 10_000), Verdict::Taken);
        assert_eq!(rate.take(t0 + Duration::from_secs(2), 2_000_000), Verdict::Dropped);
        assert_eq!(rate.take(t0 + Duration::from_secs(6), 2_000_000), Verdict::Dropped, "its excess began at 2 s");
        assert_eq!(rate.take(t0 + Duration::from_secs(7), 2_000_000), Verdict::Cut);
    }

    #[test]
    fn a_keyframe_of_a_small_picture_fits_a_low_rate() {
        let mut rate = Rate::new(1);
        assert_eq!(rate.take(Instant::now(), 200_000), Verdict::Taken);
    }
}
