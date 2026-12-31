#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use proptest::prelude::*;

use super::*;
use crate::test_support::build_probe;

/// Cases per property: 1000 in `cargo test`, more for a soak run with
/// `OXRTC_PROPTEST_CASES=200000` (see `fuzz/README.md`).
fn cases() -> u32 {
    std::env::var("OXRTC_PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(1000)
}

fn encode_one(source: u8, datagram: &[u8]) -> Vec<u8> {
    let len = datagram.len().min(u16::MAX as usize) as u16;
    let mut out = vec![source];
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(datagram.get(..usize::from(len)).unwrap_or(datagram));
    out
}

#[test]
fn a_probe_from_a_neighbour_passes_the_harness() {
    let data = encode_one(0, &build_probe("urn:uuid:a", &["dn:NetworkVideoTransmitter"], &[]));
    assert_eq!(wsd_responder(&data), Ok(()));
}

#[test]
fn a_flood_of_distinct_probes_from_one_source_in_one_instant_passes() {
    let mut data = Vec::new();
    for n in 0..300 {
        data.extend(encode_one(4, &build_probe(&format!("urn:uuid:{n}"), &[], &[])));
    }
    assert_eq!(wsd_responder(&data), Ok(()));
}

#[test]
fn spoofed_sources_are_never_answered_in_the_harness() {
    let mut data = Vec::new();
    for n in 0..20 {
        data.extend(encode_one(2, &build_probe(&format!("urn:uuid:{n}"), &[], &[])));
    }
    assert_eq!(wsd_responder(&data), Ok(()));
}

/// Every seed of `fuzz/seeds/wsd_responder/` (and every crash a fuzzer found,
/// once copied there) through its harness, in `cargo test`.
#[test]
fn fuzz_seeds_replay() {
    let seeds = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/wsd_responder");
    let mut replayed = 0;
    for entry in std::fs::read_dir(&seeds).unwrap() {
        let path = entry.unwrap().path();
        let data = std::fs::read(&path).unwrap();
        assert_eq!(wsd_responder(&data), Ok(()), "{}", path.display());
        replayed += 1;
    }
    assert!(replayed >= 5, "only {replayed} seeds under {}", seeds.display());
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    /// Random bytes, of any length and shape.
    #[test]
    fn random_bytes_never_break_a_limit(data in prop::collection::vec(any::<u8>(), 0..4000)) {
        prop_assert_eq!(wsd_responder(&data), Ok(()));
    }

    /// Probes and resolves built from a small vocabulary (so some match and
    /// some do not), from every kind of source, at any pace.
    #[test]
    fn real_looking_requests_never_break_a_limit(
        requests in prop::collection::vec(
            (
                any::<u8>(),
                prop::sample::select(vec!["", "dn:NetworkVideoTransmitter", "tds:Device", "tds:Printer", "dn:NetworkVideoTransmitter tds:Device"]),
                prop::sample::select(vec!["", "onvif://www.onvif.org/type", "onvif://www.onvif.org/name/A", "onvif://www.onvif.org/location/x", "onvif://www.onvif.org/Profile/S"]),
                0u32..40,
            ),
            0..120,
        )
    ) {
        let mut data = Vec::new();
        for (source, types, scopes, id) in requests {
            let types: Vec<&str> = types.split(' ').filter(|t| !t.is_empty()).collect();
            let scopes: Vec<&str> = if scopes.is_empty() { Vec::new() } else { vec![scopes] };
            data.extend(encode_one(source, &build_probe(&format!("urn:uuid:{id}"), &types, &scopes)));
        }
        prop_assert_eq!(wsd_responder(&data), Ok(()));
    }
}
