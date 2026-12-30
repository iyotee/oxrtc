//! Where the pictures of a bare video stream belong in time: it carries no
//! timestamps, so they come from a rate (the VUI's, or the source's `#fps=`)
//! or, when nothing says, from the pace the pictures arrive at.
//!
//! go2rtc dates each unit with the clock of its arrival (`Now90000()`): on a
//! live stream that is the network's jitter, and on a file read in bursts it
//! stacks a whole read on one instant. A rate gives steps that never drift
//! (each time is computed from the count, not added to the last one); without
//! one, the step is the pace of the last sixteen pictures, so that a burst of
//! them is spread over the time its sender took to make them.

use std::collections::VecDeque;
use std::time::Duration;

use tokio::time::Instant;

use crate::reader::RawError;
use crate::sps_timing::Rate;

/// The clock of video, in Hz.
const CLOCK: u32 = 90_000;
/// The pictures the pace is estimated over.
const WINDOW: u32 = 16;
/// The step before the pace is known: 25 pictures a second.
const FIRST_STEP: Duration = Duration::from_millis(40);
/// The shortest and longest step a pace gives.
const SHORTEST: Duration = Duration::from_millis(1);
const LONGEST: Duration = Duration::from_secs(1);
/// The pictures of a burst arrive together: a pace is read only from a window
/// that spans this much.
const MIN_SPAN: Duration = Duration::from_millis(20);
/// How far the pictures' times may run ahead of the wall clock, and behind it,
/// before they are put back on it (a sender that paused, a burst that was long).
const AHEAD: Duration = Duration::from_secs(3);
const BEHIND: Duration = Duration::from_secs(1);

/// The source's `#fps=` as a rate, or why it is refused.
pub(crate) fn fps_rate(fps: Option<(u32, u32)>) -> Result<Option<Rate>, RawError> {
    let Some((num, den)) = fps else { return Ok(None) };
    match Rate::new(u64::from(num), u64::from(den)) {
        Some(rate) => Ok(Some(rate)),
        None => Err(RawError::Protocol("the #fps= rate is outside 0.1 to 1000 pictures a second".to_owned())),
    }
}

/// How the pictures are dated.
#[derive(Debug)]
pub(crate) enum Dater {
    /// Nothing known yet: the first picture decides.
    Unset,
    /// A rate: half-periods counted (a field is one, a frame two), exactly.
    Rate { rate2: Rate, halves: u64, base: i64, field_aware: bool, last: Option<i64> },
    /// The pace of arrival.
    Pace(Pace),
}

/// The arrival-dated clock: the instants pictures arrived at, each with the
/// number of pictures that arrived together at it (a read that held several).
#[derive(Debug)]
pub(crate) struct Pace {
    groups: VecDeque<(Instant, u32)>,
    first: Instant,
    last: i64,
    step: Duration,
}

fn ticks(d: Duration) -> i64 {
    i64::try_from(d.as_nanos() * u128::from(CLOCK) / 1_000_000_000).unwrap_or(i64::MAX)
}

impl Pace {
    fn new(now: Instant) -> Self {
        Self { groups: VecDeque::from([(now, 1)]), first: now, last: 0, step: FIRST_STEP }
    }

    /// The pace of the last [`WINDOW`] pictures that came before the newest
    /// group: the time from the oldest group to the newest, over the pictures
    /// between them. A group is never cut, so a burst is not read as a rate
    /// that changes as it slides out of the window.
    fn estimate(&mut self) {
        let (Some(&(oldest, _)), Some(&(newest, newest_count))) = (self.groups.front(), self.groups.back()) else {
            return;
        };
        let total: u32 = self.groups.iter().map(|(_, n)| *n).sum();
        let before = total.saturating_sub(newest_count);
        let span = newest.saturating_duration_since(oldest);
        if span >= MIN_SPAN && before > 0 {
            self.step = (span / before).clamp(SHORTEST, LONGEST);
        }
    }

    fn next(&mut self, now: Instant) -> i64 {
        match self.groups.back_mut() {
            Some((at, count)) if *at == now => *count = count.saturating_add(1),
            _ => self.groups.push_back((now, 1)),
        }
        // Old groups go while the ones after them still hold a window's worth.
        while self.groups.len() > 2 {
            let total: u32 = self.groups.iter().map(|(_, n)| *n).sum();
            let newest = self.groups.back().map_or(0, |(_, n)| *n);
            let oldest = self.groups.front().map_or(0, |(_, n)| *n);
            if total.saturating_sub(newest).saturating_sub(oldest) < WINDOW {
                break;
            }
            self.groups.pop_front();
        }
        self.estimate();
        let wall = ticks(now.saturating_duration_since(self.first));
        let mut at = self.last.saturating_add(ticks(self.step));
        let ahead = wall.saturating_add(ticks(AHEAD));
        if at > ahead {
            at = ahead;
        } else if at < wall.saturating_sub(ticks(BEHIND)) {
            at = wall;
        }
        self.last = at.max(self.last.saturating_add(1));
        self.last
    }
}

impl Dater {
    /// Dates by `rate` from now on: the next picture follows `after`.
    /// `field_aware`: a picture that is a field lasts half a frame.
    pub fn at_rate(rate: Rate, after: Option<i64>, field_aware: bool) -> Self {
        let rate2 = Rate { num: rate.num.saturating_mul(2), den: rate.den };
        let base = after.map_or(0, |last| last.saturating_add(rate2.ticks(2, CLOCK)));
        Self::Rate { rate2, halves: 0, base, field_aware, last: None }
    }

    /// Whether the times follow the stream's own clock (a rate), not the arrival.
    pub fn follows_stream(&self) -> bool {
        matches!(self, Self::Rate { .. })
    }

    /// The rate it dates by, if one.
    pub fn rate(&self) -> Option<Rate> {
        match self {
            Self::Rate { rate2, .. } => Rate::new(u64::from(rate2.num / 2), u64::from(rate2.den)),
            _ => None,
        }
    }

    /// The time of the last picture dated, if any.
    pub fn last(&self) -> Option<i64> {
        match self {
            Self::Unset => None,
            Self::Rate { last, .. } => *last,
            Self::Pace(pace) => Some(pace.last),
        }
    }

    /// The time of the next picture, which arrived at `now`; `field` when it is
    /// the picture of one field.
    pub fn next(&mut self, now: Instant, field: bool) -> i64 {
        match self {
            Self::Unset => {
                *self = Self::Pace(Pace::new(now));
                0
            }
            Self::Rate { rate2, halves, base, field_aware, last } => {
                let at = base.saturating_add(rate2.ticks(*halves, CLOCK));
                *halves += if field && *field_aware { 1 } else { 2 };
                *last = Some(at);
                at
            }
            Self::Pace(pace) => pace.next(now),
        }
    }
}

#[cfg(test)]
#[path = "dater_tests.rs"]
mod tests;
