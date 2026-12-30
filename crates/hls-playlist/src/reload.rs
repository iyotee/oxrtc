//! What a [`Window`] says about the next request and the live edge: the query
//! of a blocking reload and a delta update (`_HLS_msn`, `_HLS_part`,
//! `_HLS_skip`), the hold-back values and where to join.

use std::fmt::Write as _;

use crate::window::Window;

/// Which delta update to ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipRequest {
    /// `_HLS_skip=YES`: segments.
    Segments,
    /// `_HLS_skip=v2`: segments and date ranges.
    SegmentsAndDateRanges,
}

/// A place to start reading: a segment, or a part of one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    /// The media sequence number.
    pub msn: u64,
    /// The part, when the start is inside the segment.
    pub part: Option<u32>,
}

impl Window {
    /// `HOLD-BACK`: how far from the end a client that reads whole segments
    /// starts; three target durations when the origin does not say.
    pub fn hold_back_us(&self) -> u64 {
        self.server_control.hold_back_us.unwrap_or_else(|| self.target_us.saturating_mul(3))
    }

    /// `PART-HOLD-BACK`; three part targets when the origin does not say, and
    /// none when the playlist has no parts.
    pub fn part_hold_back_us(&self) -> Option<u64> {
        let part = self.part_target_us?;
        Some(self.server_control.part_hold_back_us.unwrap_or_else(|| part.saturating_mul(3)))
    }

    /// The delta update to ask for when the copy held is `age_us` old:
    /// only while it is younger than half of `CAN-SKIP-UNTIL` (RFC 8216bis).
    pub fn skip_request(&self, age_us: u64) -> Option<SkipRequest> {
        let until = self.server_control.can_skip_until_us?;
        if self.next_msn.is_none() || self.ended || age_us >= until / 2 {
            return None;
        }
        Some(if self.server_control.can_skip_dateranges {
            SkipRequest::SegmentsAndDateRanges
        } else {
            SkipRequest::Segments
        })
    }

    /// The next thing the playlist does not have: a segment, and in a playlist
    /// with parts the part of it. `MSN+1`, part 0, once the open segment has
    /// no room for another part.
    fn wanted(&self, end: u64) -> (u64, Option<usize>) {
        let Some(part_target) = self.part_target_us else { return (end, None) };
        let Some(open) = &self.open else { return (end, Some(0)) };
        let held = open.parts.iter().fold(0u64, |s, p| s.saturating_add(p.duration_us));
        if self.target_us > 0 && held.saturating_add(part_target / 2) >= self.target_us {
            (end.saturating_add(1), Some(0))
        } else {
            (end, Some(open.parts.len()))
        }
    }

    /// The query of the next reload, without the `?` (empty when the origin
    /// takes none): the blocking reload of what is not yet published when
    /// `CAN-BLOCK-RELOAD=YES`, and the delta update asked for. In the order
    /// of the names, as RFC 8216bis asks.
    pub fn reload_query(&self, skip: Option<SkipRequest>) -> String {
        let mut query = String::new();
        if let Some(end) = self.next_msn
            && self.server_control.can_block_reload
            && !self.ended
        {
            let (msn, part) = self.wanted(end);
            let _ = write!(query, "_HLS_msn={msn}");
            if let Some(part) = part {
                let _ = write!(query, "&_HLS_part={part}");
            }
        }
        if let Some(skip) = skip
            && self.server_control.can_skip_until_us.is_some()
        {
            let value = match skip {
                SkipRequest::SegmentsAndDateRanges if self.server_control.can_skip_dateranges => "v2",
                _ => "YES",
            };
            let amp = if query.is_empty() { "" } else { "&" };
            let _ = write!(query, "{amp}_HLS_skip={value}");
        }
        query
    }

    /// Where to start reading a live playlist: the newest keyframe start (an
    /// independent part, or a segment) at least the hold-back from the end;
    /// the oldest segment when the playlist is too short for that, or has
    /// ended. None before anything is held.
    pub fn join_point(&self) -> Option<Position> {
        let oldest = self.held.front().map(|h| Position { msn: h.msn, part: None });
        if self.ended {
            return oldest;
        }
        let hold_back = self.part_hold_back_us().unwrap_or_else(|| self.hold_back_us());
        let mut behind = 0u64;
        if let (Some(open), Some(msn)) = (&self.open, self.next_msn) {
            for (index, part) in open.parts.iter().enumerate().rev() {
                behind = behind.saturating_add(part.duration_us);
                if part.independent && !part.gap && behind >= hold_back {
                    return Some(Position { msn, part: u32::try_from(index).ok() });
                }
            }
        }
        for held in self.held.iter().rev() {
            let before = behind;
            if self.part_target_us.is_some() {
                for (index, part) in held.segment.parts.iter().enumerate().rev() {
                    behind = behind.saturating_add(part.duration_us);
                    if part.independent && !part.gap && behind >= hold_back {
                        let part = u32::try_from(index).ok().filter(|&i| i > 0);
                        return Some(Position { msn: held.msn, part });
                    }
                }
            }
            behind = before.saturating_add(held.segment.duration_us);
            if behind >= hold_back && !held.segment.gap {
                return Some(Position { msn: held.msn, part: None });
            }
        }
        oldest.or_else(|| self.next_msn.map(|msn| Position { msn, part: None }))
    }
}
