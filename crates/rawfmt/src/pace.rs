//! The stream's clock against the wall clock: where a frame belongs in time,
//! and when it may be published without running ahead.

use std::time::Duration;

use tokio::time::Instant;

/// A step of the stream's clock this far from the wall clock, forward or
/// back, is a restart of it (the core's timeline takes the same: 10 s).
pub(crate) const JUMP: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy)]
struct Anchor {
    wall: Instant,
    media_ns: i128,
}

/// Maps a stream's media times to the wall clock from its first frame.
#[derive(Debug, Default)]
pub(crate) struct Clock {
    anchor: Option<Anchor>,
    high_ns: i128,
}

/// Where a frame goes.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Placement {
    /// The wall-clock time the stream's clock gives the frame.
    pub due: Instant,
    /// Whether the clock jumped and was placed again at this frame.
    pub jumped: bool,
}

impl Clock {
    /// The next frame is the first of a new stretch.
    pub fn reset(&mut self) {
        self.anchor = None;
        self.high_ns = 0;
    }

    /// Places a frame whose media time is `media_ns` nanoseconds, seen at `now`.
    pub fn place(&mut self, now: Instant, media_ns: i128) -> Placement {
        let Some(anchor) = self.anchor else {
            self.anchor = Some(Anchor { wall: now, media_ns });
            self.high_ns = 0;
            return Placement { due: now, jumped: false };
        };
        let rel = media_ns.saturating_sub(anchor.media_ns);
        let elapsed = i128::try_from(now.saturating_duration_since(anchor.wall).as_nanos()).unwrap_or(i128::MAX);
        let jump = JUMP.as_nanos() as i128;
        if rel.saturating_sub(elapsed) > jump || rel < self.high_ns.saturating_sub(jump) {
            self.anchor = Some(Anchor { wall: now, media_ns });
            self.high_ns = 0;
            return Placement { due: now, jumped: true };
        }
        self.high_ns = self.high_ns.max(rel);
        let ahead = Duration::from_nanos(u64::try_from(rel.unsigned_abs()).unwrap_or(u64::MAX));
        let due = if rel >= 0 { anchor.wall.checked_add(ahead) } else { anchor.wall.checked_sub(ahead) };
        Placement { due: due.unwrap_or(anchor.wall), jumped: false }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: i128 = 1_000_000;

    #[tokio::test(start_paused = true)]
    async fn the_first_frame_anchors_and_later_ones_follow_the_stream_clock() {
        let mut clock = Clock::default();
        let t0 = Instant::now();
        assert_eq!(clock.place(t0, 5_000 * MS).due, t0);
        let p = clock.place(t0, 5_040 * MS);
        assert_eq!(p.due, t0 + Duration::from_millis(40));
        assert!(!p.jumped);
        let early = clock.place(t0, 4_900 * MS);
        assert_eq!(early.due, t0 - Duration::from_millis(100), "sound made before the picture keeps its offset");
    }

    #[tokio::test(start_paused = true)]
    async fn a_jump_forward_or_back_places_the_clock_again() {
        let mut clock = Clock::default();
        let t0 = Instant::now();
        clock.place(t0, 0);
        let ahead = clock.place(t0, 3_600_000 * MS);
        assert!(ahead.jumped);
        assert_eq!(ahead.due, t0);
        clock.place(t0, 3_600_040 * MS);
        let back = clock.place(t0, 0);
        assert!(back.jumped, "an hour back is a restart");
        let near = clock.place(t0, 20 * MS);
        assert!(!near.jumped && near.due == t0 + Duration::from_millis(20));
    }

    #[tokio::test(start_paused = true)]
    async fn a_stream_that_keeps_to_the_wall_clock_never_jumps() {
        let mut clock = Clock::default();
        let t0 = Instant::now();
        for i in 0..2_000 {
            tokio::time::advance(Duration::from_millis(40)).await;
            assert!(!clock.place(Instant::now(), i * 40 * MS).jumped);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn reset_forgets_the_anchor() {
        let mut clock = Clock::default();
        let t0 = Instant::now();
        clock.place(t0, 0);
        clock.reset();
        assert_eq!(clock.place(t0, 90_000 * MS).due, t0);
    }
}
