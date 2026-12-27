#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use proptest::prelude::*;

use super::*;

/// Cases per property: 1000 in `cargo test`, more for a soak run with
/// `OXRTC_PROPTEST_CASES=200000` (see `fuzz/README.md`).
fn cases() -> u32 {
    std::env::var("OXRTC_PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(1000)
}

fn one_envelope(xaddr: &str) -> Vec<u8> {
    format!(
        r#"<e:Envelope xmlns:e="http://www.w3.org/2003/05/soap-envelope" xmlns:d="http://schemas.xmlsoap.org/ws/2005/04/discovery"><e:Body><d:ProbeMatches><d:ProbeMatch><d:XAddrs>{xaddr}</d:XAddrs></d:ProbeMatch></d:ProbeMatches></e:Body></e:Envelope>"#
    )
    .into_bytes()
}

/// Encodes one `(source, datagram)` pair the way [`decode_stream`] reads it
/// back: a byte, a 16-bit big-endian length, the bytes.
fn encode_one(source: u8, datagram: &[u8]) -> Vec<u8> {
    let len = datagram.len().min(u16::MAX as usize) as u16;
    let mut out = vec![source];
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(datagram.get(..usize::from(len)).unwrap_or(datagram));
    out
}

#[test]
fn a_well_formed_stream_of_two_datagrams_is_read_back_whole() {
    let mut data = encode_one(1, &one_envelope("http://10.0.0.1/onvif"));
    data.extend(encode_one(2, &one_envelope("http://10.0.0.2/onvif")));
    let stream = decode_stream(&data);
    assert_eq!(stream.len(), 2);
    assert_eq!(stream[0].0, 1);
    assert_eq!(stream[1].0, 2);
}

#[test]
fn a_truncated_length_prefix_ends_the_stream_without_a_panic() {
    assert_eq!(decode_stream(&[9, 0]), Vec::new());
    assert_eq!(decode_stream(&[]), Vec::new());
}

#[test]
fn a_declared_length_longer_than_what_remains_is_shortened_not_refused() {
    let mut data = vec![1u8];
    data.extend_from_slice(&60_000u16.to_be_bytes());
    data.extend_from_slice(b"short");
    let stream = decode_stream(&data);
    assert_eq!(stream.len(), 1);
    assert_eq!(stream[0].1, b"short");
}

#[test]
fn a_valid_stream_through_the_full_harness_is_accepted() {
    let mut data = encode_one(1, &one_envelope("http://10.0.0.1/onvif"));
    data.extend(encode_one(2, &one_envelope("http://10.0.0.2/onvif")));
    assert_eq!(wsd_datagram(&data), Ok(()));
}

/// Every seed of `fuzz/seeds/wsd_datagram/` (and every crash a fuzzer
/// found, once copied there) through its harness, in `cargo test`.
#[test]
fn fuzz_seeds_replay() {
    let seeds = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/wsd_datagram");
    let mut replayed = 0;
    for entry in std::fs::read_dir(&seeds).unwrap() {
        let path = entry.unwrap().path();
        let data = std::fs::read(&path).unwrap();
        assert_eq!(wsd_datagram(&data), Ok(()), "{}", path.display());
        replayed += 1;
    }
    assert!(replayed >= 5, "only {replayed} seeds under {}", seeds.display());
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    /// Random bytes, of any length and shape: never a panic, never past the
    /// device bound.
    #[test]
    fn random_bytes_never_break_the_bound(data in prop::collection::vec(any::<u8>(), 0..4000)) {
        prop_assert_eq!(wsd_datagram(&data), Ok(()));
    }

    /// A stream shaped the way a flood of answers is: many envelopes, few
    /// distinct addresses, from a handful of sources.
    #[test]
    fn a_flood_of_similar_envelopes_never_breaks_the_device_bound(
        count in 0usize..1500,
        source in 0u8..6,
        xaddr in prop::sample::select(vec!["http://10.0.0.1/onvif", "http://10.0.0.2/onvif", "http://10.0.0.3/onvif"]),
    ) {
        let envelope = one_envelope(xaddr);
        let mut data = Vec::new();
        for _ in 0..count {
            data.extend(encode_one(source, &envelope));
        }
        prop_assert_eq!(wsd_datagram(&data), Ok(()));
    }
}
