//! The list semantics against what MediaMTX 1.21.3 answered, and against a
//! model: a sorted list of intervals.

use std::time::UNIX_EPOCH;

use proptest::prelude::*;

use super::*;
use crate::header::Run;

/// The duration of the segment MediaMTX was measured with.
const D: u64 = 4273;

fn at(ms: u64) -> Moment {
    Moment { time: UNIX_EPOCH + Duration::from_millis(1_000_000 + ms), offset_s: 0 }
}

fn header(ms: u64, tracks: u64, run: Option<(u8, u64)>) -> Header {
    let run = run.map(|(id, number)| Run { stream_id: [id; 16], number });
    Header { duration: Duration::from_millis(ms), tracks, run }
}

/// `(start ms, header)` to `(start ms, duration ms)`, cut to the range.
fn list(segments: &[(u64, Header)], start: Option<u64>, end: Option<u64>) -> Vec<(u64, u64)> {
    // Selection as the store makes it: from the last segment that starts by
    // `start`, those that start by `end`.
    let held: Vec<_> = segments.iter().filter(|(s, _)| end.is_none_or(|end| *s <= end)).collect();
    let from = start.map_or(0, |start| held.iter().rposition(|(s, _)| *s <= start).unwrap_or(0));
    let mut spans = concatenate(held.iter().skip(from).map(|(s, h)| (at(*s), h)));
    clamp(&mut spans, start.map(at), end.map(|end| at(end).time));
    let ms = |d: Duration| u64::try_from(d.as_millis()).unwrap();
    spans.iter().map(|s| (ms(s.start.time.duration_since(at(0).time).unwrap()), ms(s.duration))).collect()
}

#[test]
fn glued_as_mediamtx_glues_them() {
    let run = |number| header(D, 1, Some((1, number)));
    let legacy = |tracks| header(D, tracks, None);
    // One run, next number: glued whatever the times say.
    for gap in [0i64, 300, 5000, -2000] {
        let next = D.checked_add_signed(gap).unwrap();
        assert_eq!(list(&[(0, run(0)), (next, run(1))], None, None), [(0, next + D)], "gap {gap}");
    }
    for (label, second) in [("jumps", run(2)), ("repeats", run(0)), ("other run", header(D, 1, Some((2, 1))))] {
        assert_eq!(list(&[(0, run(0)), (D, second)], None, None), [(0, D), (D, D)], "{label}");
    }
    // Legacy: within one second of the end, either side, one second included.
    for (gap, glued) in [(0i64, true), (1000, true), (1001, false), (-1000, true), (-1001, false)] {
        let next = D.checked_add_signed(gap).unwrap();
        let got = list(&[(0, legacy(1)), (next, legacy(1))], None, None);
        let want = if glued { vec![(0, next + D)] } else { vec![(0, D), (next, D)] };
        assert_eq!(got, want, "gap {gap}");
    }
    assert_eq!(list(&[(0, legacy(1)), (D, legacy(2))], None, None), [(0, D), (D, D)], "other tracks");
    assert_eq!(list(&[(0, legacy(1)), (D, run(1))], None, None), [(0, D), (D, D)], "mixed");
    assert_eq!(list(&[(0, run(0)), (D, legacy(1))], None, None), [(0, D), (D, D)], "mixed");
    // A span lasts to its last segment's end, even an earlier one.
    assert_eq!(list(&[(0, run(0)), (1000, header(1000, 1, Some((1, 1))))], None, None), [(0, 2000)]);
}

#[test]
fn cut_to_a_range_as_mediamtx_cuts() {
    let two: Vec<_> = [(0, 1, 0), (D, 1, 1), (20_000, 2, 0), (20_000 + D, 2, 1)]
        .map(|(at, id, number)| (at, header(D, 1, Some((id, number)))))
        .to_vec();
    let (a, b) = ((0, 2 * D), (20_000, 2 * D));
    for (start, end, want) in [
        (None, None, vec![a, b]),
        (Some(2000), None, vec![(2000, 6546), b]),
        (None, Some(2000), vec![(0, 2000)]),
        (Some(2000), Some(5000), vec![(2000, 3000)]),
        (None, Some(0), vec![(0, 0)]),
        (Some(D), None, vec![(D, D), b]),
        (Some(2 * D), None, vec![(2 * D, 0), b]),
        (Some(2 * D + 1), None, vec![b]),
        (Some(10_000), Some(15_000), vec![]),
        (None, Some(20_000), vec![a, (20_000, 0)]),
        (Some(10_000), Some(22_000), vec![(20_000, 2000)]),
        (Some(20_000), Some(20_000), vec![(20_000, 0)]),
        (Some(5000), Some(5000), vec![(5000, 0)]),
        (Some(5000), Some(4000), vec![]),
        (Some(2000), Some(22_000), vec![(2000, 6546), (20_000, 2000)]),
        (Some(20_000 + 2 * D), None, vec![(20_000 + 2 * D, 0)]),
        (Some(20_000 + 2 * D + 1), None, vec![]),
        (Some(4773), Some(20_500), vec![(4773, 3773), (20_000, 500)]),
        // MediaMTX answers -1 s here.
        (Some(3000), Some(2000), vec![]),
    ] {
        assert_eq!(list(&two, start, end), want, "{start:?} {end:?}");
    }
    // Overlapping runs: the last segment that starts by `start` is the first
    // looked at, and only the last span is cut at `end`.
    let over = [(0, header(D, 1, Some((1, 0)))), (2000, header(D, 1, Some((2, 0))))];
    assert_eq!(list(&over, Some(1000), None), [(1000, 3273), (2000, D)]);
    assert_eq!(list(&over, Some(3000), None), [(3000, 3273)]);
    assert_eq!(list(&over, None, Some(3000)), [(0, D), (2000, 1000)]);
    let nested = [(0, header(D, 1, Some((1, 0)))), (1000, header(1000, 1, Some((2, 0))))];
    assert_eq!(list(&nested, None, Some(1500)), [(0, D), (1000, 500)]);
    assert_eq!(list(&nested, Some(2500), None), []);
}

#[test]
fn a_clamped_start_is_written_in_the_offset_asked() {
    let held = header(D, 1, None);
    for (asked, offset) in [(2000u64, 19_800), (0, 3600)] {
        let mut spans = concatenate([(Moment { offset_s: 3600, ..at(0) }, &held)]);
        clamp(&mut spans, Some(Moment { offset_s: 19_800, ..at(asked) }), None);
        assert_eq!(spans.first().map(|s| s.start.offset_s), Some(offset), "asked at {asked}");
    }
}

proptest! {
    /// Segments that follow one another or not, and any range: no span leaves
    /// the range, none is out of order, and what the spans hold is what the
    /// segments held, cut to the range.
    #[test]
    fn spans_are_the_intervals_of_the_range(
        parts in prop::collection::vec((0u64..3000, 1u64..3000, any::<bool>()), 0..12),
        range in (0u64..30_000, 0u64..30_000),
    ) {
        // A model with no overlap: each segment starts where the one before
        // ends (glued) or after a gap (not).
        let mut segments: Vec<(u64, Header)> = Vec::new();
        let mut model: Vec<(u64, u64)> = Vec::new();
        let (mut now, mut run, mut number) = (0, 0u8, 0);
        for (gap, length, glued) in parts {
            if glued && !model.is_empty() {
                number += 1;
                model.last_mut().unwrap().1 = now + length;
            } else {
                (run, number) = (run + 1, 0);
                now += gap + 1;
                model.push((now, now + length));
            }
            segments.push((now, header(length, 1, Some((run, number)))));
            now += length;
        }
        let (start, end) = (range.0.min(range.1), range.0.max(range.1));
        let got = list(&segments, Some(start), Some(end));
        let want: Vec<(u64, u64)> = model
            .iter()
            .filter(|(from, to)| *to >= start && *from <= end)
            .map(|(from, to)| (*from.max(&start), to.min(&end) - from.max(&start)))
            .collect();
        for (from, length) in &got {
            prop_assert!(*from >= start && from + length <= end, "{from}+{length} leaves {start}..{end}");
        }
        prop_assert_eq!(got, want);
    }
}
