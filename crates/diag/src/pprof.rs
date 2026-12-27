//! A hand-written encoder of pprof's `profile.proto` (the format
//! `go tool pprof`, `flamegraph.pl` compatible tools and speedscope's
//! `--format pprof` all read), built straight from a [`SpanTable`]: a
//! `Function` and a `Location` stand for one span name each (there is no
//! address and no [`Mapping`], so none is written); a `Sample`'s
//! `location_id` list is the path leaf first, as the format orders a stack.
//!
//! The wire format is plain protocol buffers (proto3): a varint tag
//! `(field_number << 3) | wire_type`, then the field's own bytes; a
//! `repeated` scalar field (here `Sample.location_id` and `Sample.value`)
//! is packed - one length-delimited run of concatenated varints - because
//! the published `.proto` declares them that way (proto3's default for a
//! repeated scalar) and a reader built against it expects that. A singular
//! scalar field of `0` is never written (proto3 cannot tell "zero" from
//! "absent" on the wire, and a reader fills the same default either way);
//! every id this module hands out starts at 1, so that omission never
//! hides a real id.

use crate::proto::{Frames, Strings, Tail, finish, value_type, write_sample};
use crate::table::{OVERFLOW_PATH, SpanTable};

/// A profile this encoder ever writes is capped here: a span path is at
/// most this deep (matched to the fuzz target and to a defensive bound; a
/// real call site nests nowhere near it), so one path's locations can never
/// make the output unbounded on their own.
pub const MAX_PATH_DEPTH: usize = 256;

/// Encodes `table` as a pprof `Profile`: a `busy`/`nanoseconds` and a
/// `count`/`count` sample type. `Sample.value` is `[own busy nanoseconds,
/// count]` ([`SpanTable::rows`]: the time spent in the path itself, which is
/// what pprof's `flat` means; pprof adds the children up for `cum`).
/// `period` is 1 (the values already are totals, not a sample count to
/// scale); `time_nanos`/`duration_nanos` are given by the caller (a
/// [`crate::capture::CaptureGuard::stop`]'s own clock), not re-read here.
/// A path deeper than [`MAX_PATH_DEPTH`] is cut to its first
/// [`MAX_PATH_DEPTH`] frames (never unbounded). Samples come out sorted by
/// path, so the same table is always the same bytes.
pub fn encode(table: &SpanTable, time_nanos: i64, duration_nanos: i64) -> Vec<u8> {
    let mut strings = Strings::new();
    let busy_type = value_type(&mut strings, "busy", "nanoseconds");
    let count_type = value_type(&mut strings, "count", "count");
    let busy_index = strings.intern("busy");
    let mut frames = Frames::new();
    let mut samples = Vec::new();

    for row in table.rows() {
        let depth = row.path.len().min(MAX_PATH_DEPTH);
        let leaf_first = row.path.get(..depth).unwrap_or(row.path).iter().rev();
        let location_ids: Vec<u64> = leaf_first.map(|name| frames.id_of(name, &mut strings)).collect();
        write_sample(&mut samples, &location_ids, &[row.self_nanos as i64, row.count as i64]);
    }
    let overflow = table.overflow();
    if overflow.count > 0 {
        let location_id = frames.id_of(OVERFLOW_PATH, &mut strings);
        write_sample(&mut samples, &[location_id], &[overflow.busy_nanos as i64, overflow.count as i64]);
    }

    finish(&Tail {
        sample_types: &[busy_type.clone(), count_type],
        samples: &samples,
        frames: &frames,
        strings: &strings,
        time_nanos,
        duration_nanos,
        period_type: &busy_type, // Profile.period_type
        period: 1,
        default_sample_type: busy_index,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
    use super::*;
    use crate::proto::write_bytes_field;
    use crate::wire::{check_profile, packed, read_fields};

    fn strings_of(bytes: &[u8]) -> Vec<String> {
        read_fields(bytes)
            .unwrap()
            .iter()
            .filter(|f| f.number == 6)
            .map(|f| String::from_utf8_lossy(f.bytes).into_owned())
            .collect()
    }

    fn samples_of(bytes: &[u8]) -> Vec<(Vec<u64>, Vec<u64>)> {
        read_fields(bytes)
            .unwrap()
            .iter()
            .filter(|f| f.number == 2)
            .map(|sample| {
                let inner = read_fields(sample.bytes).unwrap();
                let ids = packed(inner.iter().find(|f| f.number == 1).unwrap().bytes).unwrap();
                let values = packed(inner.iter().find(|f| f.number == 2).unwrap().bytes).unwrap();
                (ids, values)
            })
            .collect()
    }

    #[test]
    fn string_table_starts_empty_and_every_name_is_findable() {
        let mut table = SpanTable::default();
        table.record(&["root", "leaf"], 1_000);
        let strings = strings_of(&encode(&table, 0, 0));
        assert_eq!(strings.first(), Some(&String::new()), "index 0 is the empty string");
        for name in ["root", "leaf", "busy", "nanoseconds", "count"] {
            assert!(strings.contains(&name.to_string()), "{name} is in the string table");
        }
    }

    #[test]
    fn an_encoded_table_passes_the_structural_check() {
        let mut table = SpanTable::default();
        table.record(&["a", "b", "c"], 5);
        table.record(&["a", "d"], 7);
        let summary = check_profile(&encode(&table, 1_700_000_000_000_000_000, 60_000_000_000)).unwrap();
        // Three distinct names on one path plus one more: four frames, two samples.
        assert_eq!((summary.samples, summary.locations, summary.functions), (2, 4, 4));
    }

    #[test]
    fn an_empty_table_is_a_valid_profile_with_no_sample() {
        let summary = check_profile(&encode(&SpanTable::default(), 0, 0)).unwrap();
        assert_eq!((summary.samples, summary.locations, summary.functions), (0, 0, 0));
    }

    #[test]
    fn the_checker_refuses_a_broken_profile() {
        let mut table = SpanTable::default();
        table.record(&["a"], 5);
        let good = encode(&table, 0, 0);
        assert!(check_profile(&good).is_ok());
        // A cut profile, and a string table whose first entry is not empty.
        assert!(
            check_profile(good.get(..good.len() - 3).unwrap()).is_err()
                || check_profile(good.get(..good.len() - 4).unwrap()).is_err()
        );
        let mut bad = Vec::new();
        write_bytes_field(&mut bad, 6, b"x");
        assert!(check_profile(&bad).is_err());
    }

    #[test]
    fn the_same_table_is_always_the_same_bytes() {
        let mut table = SpanTable::default();
        for name in ["q", "w", "e", "r", "t", "y"] {
            table.record(&["root", name], 3);
        }
        assert_eq!(encode(&table, 1, 2), encode(&table, 1, 2));
    }

    #[test]
    fn location_id_lists_the_path_leaf_first() {
        let mut table = SpanTable::default();
        table.record(&["root", "middle", "leaf"], 42);
        let bytes = encode(&table, 0, 0);
        let (ids, _) = samples_of(&bytes).remove(0);
        assert_eq!(ids.len(), 3);
        // Ids are handed out in the order the encoder first sees a name,
        // leaf first (it walks the path in reverse), so leaf < middle < root.
        assert!(ids[0] < ids[1] && ids[1] < ids[2]);
    }

    #[test]
    fn a_sample_value_pair_is_own_busy_nanos_then_count() {
        let mut table = SpanTable::default();
        table.record(&["x"], 10);
        table.record(&["x"], 20);
        table.record(&["x", "y"], 4);
        let samples = samples_of(&encode(&table, 0, 0));
        // "x" total 30 over 2 spans, of which 4 is "y": own time 26.
        assert_eq!(samples.iter().map(|(_, v)| v.clone()).collect::<Vec<_>>(), vec![vec![26, 2], vec![4, 1]]);
    }

    #[test]
    fn sample_count_matches_the_table_plus_overflow() {
        let mut table = SpanTable::default();
        table.record(&["a"], 1);
        table.record(&["a", "b"], 2);
        table.record(&["a", "c"], 3);
        assert_eq!(check_profile(&encode(&table, 0, 0)).unwrap().samples, 3, "one Sample per distinct path");

        for i in 0..crate::table::MAX_PATHS {
            let name: &'static str = Box::leak(format!("gen-{i}").into_boxed_str());
            table.record(&[name], 1);
        }
        table.record(&["past-the-cap"], 9);
        // The table never holds more than MAX_PATHS distinct paths (the 3
        // original ones count towards that cap too); everything beyond it
        // folds into one shared overflow entry: one extra sample, never one
        // per overflowed path.
        let summary = check_profile(&encode(&table, 0, 0)).unwrap();
        assert_eq!(summary.samples, crate::table::MAX_PATHS + 1);
        assert!(strings_of(&encode(&table, 0, 0)).contains(&OVERFLOW_PATH.to_string()));
    }

    #[test]
    fn a_path_deeper_than_the_bound_is_cut_not_refused() {
        let names: Vec<&'static str> = std::iter::repeat_n("deep", MAX_PATH_DEPTH + 40).collect();
        let mut table = SpanTable::default();
        table.record(&names, 1);
        let samples = samples_of(&encode(&table, 0, 0));
        assert_eq!(samples[0].0.len(), MAX_PATH_DEPTH);
    }

    #[test]
    fn an_empty_name_and_a_multibyte_name_encode_validly() {
        let mut table = SpanTable::default();
        table.record(&["", "caf\u{e9}\u{0}\u{1f600}"], 1);
        check_profile(&encode(&table, 0, 0)).unwrap();
    }
}
