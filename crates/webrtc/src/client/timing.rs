//! The dates of a pulled session's frames on the stream's timeline (F29 WP2,
//! D12), line by line, and what aligns sound with picture.
//!
//! A line's RTP clock is the sender's and says nothing of the other line's,
//! so two things place it:
//!
//! - **arrival**: the first packet of a line sits where the wall clock put its
//!   arrival, and the RTP clock counts on from there;
//! - **the sender's own report** (RTCP SR): it pairs an RTP time with an NTP
//!   time of the same sender clock for *every* line, so the lines are moved
//!   by what separates their arrival-based dates from their NTP dates. The
//!   move is taken slowly ([`SLEW_DIVISOR`]): a line's dates never stop
//!   counting and never run backwards faster than a tenth of the time, so
//!   neither the picture nor the sound stutters while the two come together.
//!
//! A report that would move a line by more than [`MAX_ALIGNMENT`] is not
//! believed (a sender with a clock of its own: the line keeps its arrival
//! dates). A line whose RTP time jumps by more than [`JUMP`] either way (a
//! sender restarted behind the same connection) goes on from where its dates
//! were, not from the new RTP time: the timeline has no hole and no replay.

use std::time::{Duration, SystemTime};

use str0m::rtp::rtcp::SenderInfo;

/// A step of RTP time past which the line is taken to have restarted.
pub(crate) const JUMP: Duration = Duration::from_secs(10);
/// The most a sender report may move a line from its arrival-based dates.
pub(crate) const MAX_ALIGNMENT: Duration = Duration::from_secs(2);
/// A move toward the aligned date is at most one tenth of the time elapsed.
pub(crate) const SLEW_DIVISOR: i64 = 10;
/// How far past its last date a line that restarted goes on, in milliseconds.
const RESTART_STEP_MS: i64 = 1;

/// One line's dates, in ticks of its own clock.
pub(crate) struct Timing {
    clock_rate: u32,
    /// An RTP time and the date, on the timeline, of the first unit.
    origin: (u64, i64),
    /// The last unit's RTP time and date.
    last: Option<(u64, i64)>,
    /// The move being taken, and where it is going.
    offset: i64,
    target: i64,
    /// Restarts seen, for the line's own log.
    pub(crate) restarts: u64,
}

impl Timing {
    pub(crate) fn new(clock_rate: u32, first_time: u64, first_date: i64) -> Self {
        Self {
            clock_rate: clock_rate.max(1),
            origin: (first_time, first_date),
            last: None,
            offset: 0,
            target: 0,
            restarts: 0,
        }
    }

    /// The date of the first unit, before any alignment.
    #[cfg(test)]
    pub(crate) fn first_date(&self) -> i64 {
        self.origin.1
    }

    fn jump_ticks(&self) -> u64 {
        JUMP.as_secs().saturating_mul(u64::from(self.clock_rate))
    }

    /// Where `time` sits by arrival alone, with no alignment.
    pub(crate) fn position(&self, time: u64) -> i64 {
        (time.wrapping_sub(self.origin.0) as i64).saturating_add(self.origin.1)
    }

    /// The date of a unit of RTP time `time`.
    pub(crate) fn date(&mut self, time: u64) -> i64 {
        if let Some((last_time, last_date)) = self.last {
            let step = time.wrapping_sub(last_time) as i64;
            if step.unsigned_abs() > self.jump_ticks() {
                let ms = i64::from(self.clock_rate) * RESTART_STEP_MS / 1000;
                self.origin = (time, last_date.saturating_add(ms.max(1)).saturating_sub(self.offset));
                self.restarts += 1;
            } else if self.offset != self.target {
                let room = step.abs() / SLEW_DIVISOR;
                let wanted = self.target - self.offset;
                self.offset += wanted.clamp(-room, room);
            }
        }
        let date = self.position(time).saturating_add(self.offset);
        self.last = Some((time, date));
        date
    }

    /// The sender says RTP time `rtp` is the wall instant that is `expected`
    /// ticks of this line's clock on the timeline. Returns whether it was
    /// believed.
    pub(crate) fn align(&mut self, rtp: u64, expected: i64) -> bool {
        let target = expected.saturating_sub(self.position(rtp));
        let limit =
            i64::try_from(MAX_ALIGNMENT.as_secs().saturating_mul(u64::from(self.clock_rate))).unwrap_or(i64::MAX);
        if target.abs() > limit {
            return false;
        }
        self.target = target;
        true
    }

    pub(crate) fn clock_rate(&self) -> u32 {
        self.clock_rate
    }
}

/// The common reference of a session's sender reports: the first report's
/// NTP time and the date, in microseconds, its RTP time had by arrival.
#[derive(Default)]
pub(crate) struct Reference {
    anchor: Option<(SystemTime, i64)>,
}

/// A sender report as the lines use it: the sender's NTP time and the RTP
/// time (32 bits, as sent) it stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Report {
    pub(crate) ntp: SystemTime,
    pub(crate) rtp: u32,
}

impl Report {
    /// The report str0m read, or none from a sender that had sent nothing on the line yet: its RTP time stands
    /// for no unit (str0m and pion write such reports, dated from 0), and taken as the session's reference it
    /// would move every line by hundreds of milliseconds, a tenth of the time at a time.
    pub(crate) fn read(info: &SenderInfo) -> Option<Self> {
        (info.sender_packet_count > 0).then(|| Self {
            ntp: info.ntp_time,
            rtp: u32::try_from(info.rtp_time.numer() & u64::from(u32::MAX)).unwrap_or(0),
        })
    }
}

impl Reference {
    /// Aligns `timing` by `report`, which was read while the unit of RTP time
    /// `now_time` was being delivered (the report's 32-bit RTP time is placed
    /// next to it). Returns whether the report was believed.
    pub(crate) fn align(&mut self, timing: &mut Timing, report: Report, now_time: u64) -> bool {
        let behind = i64::from((report.rtp as i32).wrapping_sub(now_time as u32 as i32));
        let rtp = now_time.wrapping_add_signed(behind);
        let clock = i128::from(timing.clock_rate());
        let position_us = i128::from(timing.position(rtp)) * 1_000_000 / clock;
        let (anchor_ntp, anchor_us) = *self.anchor.get_or_insert((report.ntp, i64::try_from(position_us).unwrap_or(0)));
        let since = match report.ntp.duration_since(anchor_ntp) {
            Ok(after) => i128::try_from(after.as_micros()).unwrap_or(0),
            Err(before) => -i128::try_from(before.duration().as_micros()).unwrap_or(0),
        };
        let expected_us = i128::from(anchor_us) + since;
        let expected = i64::try_from(expected_us * clock / 1_000_000).unwrap_or(0);
        timing.align(rtp, expected)
    }
}

#[cfg(test)]
#[path = "timing_tests.rs"]
mod tests;
