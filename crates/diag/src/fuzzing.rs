//! Behind the `fuzzing` feature only: the harness `fuzz/fuzz_targets/pprof_encode.rs`
//! drives, and this module's own proptest twins (`src/fuzzing_tests.rs`) run
//! at `cargo test` time with no nightly toolchain.
//!
//! A real call site's span name is a `&'static str` literal chosen by a
//! developer, never attacker input; what the encoder must survive is an
//! arbitrary *table* (any names, any counts) built once the table is full
//! of real data, and arbitrary *byte counts* at the edges of a `u64`. This
//! harness builds such a table from fuzzer bytes against a small fixed
//! name alphabet (real names are a few dozen call sites, not an unbounded
//! set) and checks the invariants [`crate::pprof`] promises.

use crate::pprof::{MAX_PATH_DEPTH, encode};
use crate::table::{MAX_PATHS, SpanTable};
use crate::wire::check_profile;

/// The span names a fuzzed table is built from: enough to exercise shared
/// and distinct `Function`/`Location` ids, short enough that a crash
/// reproduces in one glance.
const NAMES: &[&str] = &[
    "a",
    "b",
    "c",
    "hub_publish",
    "hub_fan_out",
    "queue_push",
    "queue_drop",
    "",
    "caf\u{e9}\u{0}\u{1f600}",
    "a very long span name that no call site would ever use, to move the string table past one byte of length",
];

/// Builds a [`SpanTable`] from `data` (a path's length and each of its
/// components taken from one byte each, modulo their bound) and encodes
/// it. Returns an error naming the invariant that broke; a panic anywhere
/// below it is cargo-fuzz's own signal, caught by the harness.
pub fn pprof_encode(data: &[u8]) -> Result<(), &'static str> {
    let table = table_from_bytes(data);
    let bytes = encode(&table, 0, 0);
    // A generous bound: a few hundred bytes per path (function, location,
    // one sample, the shared string table's share), times the cap; this
    // catches an encoder that grows without bound, not a tight budget.
    let cap = (MAX_PATHS as u64).saturating_add(1).saturating_mul(512);
    if bytes.len() as u64 > cap {
        return Err("encoded profile exceeds its generous size bound");
    }
    let summary = check_profile(&bytes)?;
    let expected = table.len() + usize::from(table.overflow().count > 0);
    if summary.samples != expected {
        return Err("the profile does not hold one sample per path plus the overflow");
    }
    Ok(())
}

/// `data` as a sequence of `(depth, busy, name indices...)` records: never reads
/// past the end, never indexes outside a slice.
fn table_from_bytes(data: &[u8]) -> SpanTable {
    let mut table = SpanTable::default();
    let mut at = 0usize;
    while at < data.len() {
        let depth = 1 + usize::from(data.get(at).copied().unwrap_or(0)) % MAX_PATH_DEPTH.min(16);
        at += 1;
        // The next byte is the busy time; 255 is the edge of a `u64`, which
        // the table and the encoder must saturate, never wrap.
        let busy = match data.get(at).copied().unwrap_or(0) {
            255 => u64::MAX,
            byte => u64::from(byte) * 1_000_000,
        };
        at += 1;
        let mut path = Vec::with_capacity(depth);
        for _ in 0..depth {
            let index = usize::from(data.get(at).copied().unwrap_or(0)) % NAMES.len();
            path.push(NAMES.get(index).copied().unwrap_or("a"));
            at += 1;
        }
        table.record(&path, busy);
    }
    table
}
