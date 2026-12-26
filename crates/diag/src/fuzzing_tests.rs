//! The fuzz target's harness on stable, under proptest, and the committed
//! seeds (`fuzz/README.md`).

#![allow(clippy::unwrap_used)]

use proptest::prelude::*;

use crate::fuzzing::pprof_encode;

/// Cases per property: 1000 in `cargo test`, more with
/// `OXRTC_PROPTEST_CASES=200000` (see `fuzz/README.md`).
fn cases() -> u32 {
    std::env::var("OXRTC_PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(1000)
}

#[test]
fn empty_input_encodes_an_empty_profile() {
    assert_eq!(pprof_encode(&[]), Ok(()));
}

/// The committed seeds of the fuzz target pass.
#[test]
fn pprof_encode_seeds_pass() {
    let seeds = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/pprof_encode");
    let mut replayed = 0;
    for entry in std::fs::read_dir(&seeds).unwrap() {
        let path = entry.unwrap().path();
        let data = std::fs::read(&path).unwrap();
        assert_eq!(pprof_encode(&data), Ok(()), "seed {}", path.display());
        replayed += 1;
    }
    assert!(replayed >= 5, "only {replayed} seeds under {}", seeds.display());
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    /// Any bytes, fed through the same harness the fuzz target runs, build
    /// and encode a table without a panic and within the generous size
    /// bound `pprof_encode` checks itself.
    #[test]
    fn any_bytes_keep_the_encoders_invariants(data in prop::collection::vec(any::<u8>(), 0..4096)) {
        prop_assert_eq!(pprof_encode(&data), Ok(()));
    }
}
