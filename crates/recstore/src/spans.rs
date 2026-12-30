//! The spans a list of recordings answers: segments that follow one another
//! glued into one, then cut to the range asked. The rules are MediaMTX
//! 1.21.3's, measured on its playback server:
//!
//! - two segments with `mtxi` follow one another when they are of one run and
//!   the second's number is the first's plus one, whatever their times say;
//! - two without it (another program's files) when they hold the same tracks
//!   and the second starts within [`LEGACY_GAP`] of the first's end, before or
//!   after;
//! - one with and one without never do;
//! - a span lasts from its first segment's start to its last segment's end;
//! - a range cuts the first span's beginning (a span that ends before the
//!   range is dropped) and the last span's end, and no other.

use std::time::{Duration, SystemTime};

use crate::header::Header;

/// How far from the end of a segment without `mtxi` the next one may start and
/// still follow it.
pub const LEGACY_GAP: Duration = Duration::from_secs(1);

/// An instant and the UTC offset it is written with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Moment {
    /// The instant.
    pub time: SystemTime,
    /// The offset, in seconds east of UTC.
    pub offset_s: i32,
}

/// Recorded media with no gap in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    /// Its first instant.
    pub start: Moment,
    /// How long it lasts.
    pub duration: Duration,
}

impl Span {
    /// Its end.
    pub fn end(&self) -> SystemTime {
        later(self.start.time, self.duration)
    }
}

/// `time` and `duration` after it, held at `time` where the clock cannot say.
pub(crate) fn later(time: SystemTime, duration: Duration) -> SystemTime {
    time.checked_add(duration).unwrap_or(time)
}

/// Whether the segment `next`, starting at `at`, follows `held` which ends at
/// `end`.
fn follows(held: &Header, end: SystemTime, next: &Header, at: SystemTime) -> bool {
    match (held.run, next.run) {
        (Some(a), Some(b)) => a.stream_id == b.stream_id && a.number.checked_add(1) == Some(b.number),
        (None, None) => {
            let gap = at.duration_since(end).unwrap_or_else(|before| before.duration());
            held.tracks == next.tracks && gap <= LEGACY_GAP
        }
        _ => false,
    }
}

/// The spans of `segments`, given oldest first.
pub fn concatenate<'a>(segments: impl IntoIterator<Item = (Moment, &'a Header)>) -> Vec<Span> {
    let mut spans: Vec<Span> = Vec::new();
    let mut held: Option<(SystemTime, &Header)> = None;
    for (start, header) in segments {
        let end = later(start.time, header.duration);
        match (spans.last_mut(), held) {
            (Some(span), Some((before_end, before))) if follows(before, before_end, header, start.time) => {
                span.duration = end.duration_since(span.start.time).unwrap_or_default();
            }
            _ => spans.push(Span { start, duration: header.duration }),
        }
        held = Some((end, header));
    }
    spans
}

/// Cuts `spans` to the range from `start` to `end`, each optional. A range that
/// ends before it starts holds nothing (MediaMTX answers it with a negative
/// duration).
pub fn clamp(spans: &mut Vec<Span>, start: Option<Moment>, end: Option<SystemTime>) {
    if let (Some(start), Some(end)) = (start, end)
        && start.time > end
    {
        spans.clear();
        return;
    }
    if let Some(start) = start
        && let Some(first) = spans.first_mut()
        && first.start.time < start.time
    {
        match first.end().duration_since(start.time) {
            // What is left is written in the offset of the request.
            Ok(left) => *first = Span { start, duration: left },
            Err(_) => {
                spans.remove(0);
            }
        }
    }
    if let Some(end) = end
        && let Some(last) = spans.last_mut()
        && last.end() > end
    {
        match end.duration_since(last.start.time) {
            Ok(left) => last.duration = left,
            Err(_) => {
                spans.pop();
            }
        }
    }
}

#[cfg(test)]
#[path = "spans_tests.rs"]
mod tests;
