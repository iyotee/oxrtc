//! The fuzz target's harness on stable, under proptest: random bytes, and
//! streams close enough to a camera's device-stream parts to reach past the
//! first delimiter.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use proptest::prelude::*;

use super::*;
use crate::aes_cbc::encrypt_cbc;

const KEY: [u8; 16] = *b"0123456789abcdef";
const IV: [u8; 16] = *b"fedcba9876543210";

/// Cases per property: 1000 in `cargo test`, more for a soak run with
/// `OXRTC_PROPTEST_CASES=200000` (see `fuzz/README.md`).
fn cases() -> u32 {
    std::env::var("OXRTC_PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(1000)
}

/// One device-stream part the way a Tapo camera writes it: the delimiter
/// line, a header block, a blank line, an AES-128-CBC-encrypted body.
fn encrypted_part(plain: &[u8], content_type: &str) -> Vec<u8> {
    let body = encrypt_cbc(&KEY, &IV, plain);
    let mut out = b"--device-stream-boundary--\r\n".to_vec();
    out.extend_from_slice(format!("Content-Type: {content_type}\r\nContent-Length: {}\r\n\r\n", body.len()).as_bytes());
    out.extend_from_slice(&body);
    out
}

/// A stream the way a camera writes it: parts with and without a usable
/// length, junk between, a mix of content types.
fn stream() -> impl Strategy<Value = Vec<u8>> {
    let part = (
        prop::collection::vec(any::<u8>(), 0..300),
        prop::sample::select(vec!["video/mp2t", "application/json", "audio/mp2t"]),
        any::<bool>(),
    )
        .prop_map(|(plain, content_type, keep_length)| {
            let mut part = encrypted_part(&plain, content_type);
            if !keep_length {
                // Drop the Content-Length line: the reader must wait forever
                // rather than guess, so this exercises NoLength, not a panic.
                if let Some(at) = find_text(&part, "Content-Length") {
                    let end = find_text(&part[at..], "\r\n").map(|e| at + e + 2).unwrap_or(part.len());
                    part.drain(at..end);
                }
            }
            part
        });
    prop::collection::vec(part, 1..6).prop_map(|parts| parts.concat())
}

fn find_text(haystack: &[u8], needle: &str) -> Option<usize> {
    haystack.windows(needle.len()).position(|window| window == needle.as_bytes())
}

#[test]
fn the_harness_reads_a_valid_encrypted_stream() {
    let mut data = Vec::new();
    for i in 0..3u8 {
        data.extend_from_slice(&encrypted_part(&[0xff, 0xd8, i, 1, 2, 0xff], "video/mp2t"));
    }
    assert_eq!(tapo_stream("device-stream-boundary--", 7, &KEY, &IV, &data), Ok(()));
    assert_eq!(read("device-stream-boundary--", 7, &KEY, &IV, &data).unwrap().len(), 3);
    let mut bytes = vec![6];
    bytes.extend_from_slice(&KEY);
    bytes.extend_from_slice(&IV);
    bytes.extend_from_slice(&data);
    assert_eq!(tapo_stream_bytes(&bytes), Ok(()));
}

#[test]
fn a_short_input_is_not_a_crash() {
    assert_eq!(tapo_stream_bytes(&[]), Ok(()));
    assert_eq!(tapo_stream_bytes(&[1, 2, 3]), Ok(()));
}

/// Every seed of `fuzz/seeds/tapo_stream/` (and every crash a fuzzer found,
/// once it is copied there) through this harness, in `cargo test`.
#[test]
fn fuzz_seeds_replay() {
    let seeds = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/tapo_stream");
    let mut replayed = 0;
    for entry in std::fs::read_dir(&seeds).unwrap() {
        let path = entry.unwrap().path();
        let data = std::fs::read(&path).unwrap();
        assert_eq!(tapo_stream_bytes(&data), Ok(()), "{}", path.display());
        replayed += 1;
    }
    assert!(replayed >= 5, "only {replayed} seeds under {}", seeds.display());
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    /// Random bytes, any chunk size: never a panic, never growth past the
    /// reader's own bounds.
    #[test]
    fn random_streams(
        data in prop::collection::vec(any::<u8>(), 0..3000),
        chunk in 1usize..600,
    ) {
        prop_assert_eq!(tapo_stream("device-stream-boundary--", chunk, &KEY, &IV, &data), Ok(()));
    }

    /// Streams shaped like a camera's own device-stream parts.
    #[test]
    fn plausible_streams(data in stream(), chunk in 1usize..200) {
        prop_assert_eq!(tapo_stream("device-stream-boundary--", chunk, &KEY, &IV, &data), Ok(()));
    }

    /// The byte-driven entry point the fuzzer uses.
    #[test]
    fn fuzzer_entry(data in prop::collection::vec(any::<u8>(), 0..3000)) {
        prop_assert_eq!(tapo_stream_bytes(&data), Ok(()));
    }
}
