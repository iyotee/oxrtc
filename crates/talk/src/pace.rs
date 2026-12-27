//! The pacer: a frame leaves for the speaker no earlier than `max_lead` before
//! its time on the line's own clock, so that a file decoded faster than real
//! time is held back to the speaker's pace (with `max_lead` of it in hand
//! against the network's jitter) while a live microphone, whose frames are
//! already due when they are made, is not delayed at all.

use std::time::Duration;

use tokio::time::Instant;

/// How far behind its time a frame may be before the clock is set again: a
/// microphone that was quiet, or a line that stalled, must not send the
/// backlog in one burst.
pub const REANCHOR_AFTER: Duration = Duration::from_millis(250);

/// The pacer.
#[derive(Debug, Clone)]
pub struct Pacer {
    lead: Duration,
    /// A wall-clock instant and the line's media time that was then.
    anchor: Option<(Instant, Duration)>,
}

impl Pacer {
    /// A pacer that lets a frame go `lead` early.
    #[must_use]
    pub fn new(lead: Duration) -> Self {
        Self { lead, anchor: None }
    }

    /// When the frame at `media` (time since the line's first frame) may go.
    /// The first call fixes the clock: that frame is due at once.
    pub fn due(&mut self, media: Duration, now: Instant) -> Instant {
        let (at, from) = *self.anchor.get_or_insert((now, media));
        let on_time = at + media.saturating_sub(from);
        let early = |t: Instant| t.checked_sub(self.lead).unwrap_or(t);
        if now.saturating_duration_since(early(on_time)) > REANCHOR_AFTER {
            self.anchor = Some((now, media));
            return early(now);
        }
        early(on_time)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_fast_source_is_held_to_real_time_with_the_lead_in_hand() {
        let start = Instant::now();
        let mut pacer = Pacer::new(Duration::from_millis(200));
        let frame = Duration::from_millis(20);
        // Frame n is due at n * 20 ms - 200 ms, and the first at once.
        assert!(pacer.due(Duration::ZERO, start) <= start);
        assert!(pacer.due(frame * 10, start) <= start, "ten frames are the lead");
        assert_eq!(pacer.due(frame * 11, start), start + frame);
        assert_eq!(pacer.due(frame * 100, start), start + frame * 90);
    }

    #[tokio::test(start_paused = true)]
    async fn a_live_source_is_never_delayed() {
        let start = Instant::now();
        let mut pacer = Pacer::new(Duration::from_millis(200));
        for n in 0..50u32 {
            let now = start + Duration::from_millis(20) * n;
            assert!(pacer.due(Duration::from_millis(20) * n, now) <= now, "frame {n}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_stall_does_not_release_a_burst() {
        let start = Instant::now();
        let mut pacer = Pacer::new(Duration::from_millis(200));
        pacer.due(Duration::ZERO, start);
        // Two seconds of nothing, then frames resume at media 2 s and on.
        let later = start + Duration::from_secs(2);
        let frame = Duration::from_millis(20);
        assert!(pacer.due(Duration::from_millis(100), later) <= later, "the stale frame is due");
        let ahead = pacer.due(Duration::from_millis(100) + frame * 30, later);
        assert!(ahead > later, "a burst past the lead waits");
        assert_eq!(ahead, later + frame * 20, "the lead of 200 ms is all that goes early");
    }
}
