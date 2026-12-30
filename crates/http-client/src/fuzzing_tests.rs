//! The fuzz target's harness on stable, under proptest: random bytes, and
//! streams close enough to a camera's to reach past the first check.

use proptest::prelude::*;

use super::*;

/// Cases per property: 1000 in `cargo test`, more for a soak run with
/// `OXRTC_PROPTEST_CASES=200000` (see `fuzz/README.md`).
fn cases() -> u32 {
    std::env::var("OXRTC_PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(1000)
}

/// A stream the way a camera writes it: parts with and without a length,
/// junk between, a closing delimiter.
fn stream() -> impl Strategy<Value = Vec<u8>> {
    let part = (
        prop::collection::vec(any::<u8>(), 0..300),
        any::<bool>(),
        prop::sample::select(vec!["--frame", "----frame", "--frame ", "-- frame", "--fram"]),
        prop::sample::select(vec!["\r\n", "\n", ""]),
    )
        .prop_map(|(picture, length, delimiter, end)| {
            let mut out = format!("{delimiter}\r\nContent-Type: image/jpeg\r\n").into_bytes();
            if length {
                out.extend_from_slice(format!("Content-Length: {}\r\n", picture.len()).as_bytes());
            }
            out.extend_from_slice(b"\r\n");
            out.extend_from_slice(&picture);
            out.extend_from_slice(end.as_bytes());
            out
        });
    prop::collection::vec(part, 1..6).prop_map(|parts| parts.concat())
}

#[test]
fn the_harness_accepts_a_valid_stream_and_reads_its_pictures() {
    let mut data = Vec::new();
    for i in 0..3u8 {
        data.extend_from_slice(b"--frame\r\nContent-Type: image/jpeg\r\nContent-Length: 6\r\n\r\n");
        data.extend_from_slice(&[0xff, 0xd8, i, 1, 2, 0xff]);
        data.extend_from_slice(b"\r\n");
    }
    assert_eq!(multipart(Some("frame"), 1000, 7, &data), Ok(()));
    assert_eq!(read(Some("frame"), 1000, 7, &data).unwrap().len(), 3);
    let mut bytes = vec![1, 15, 6];
    bytes.extend_from_slice(&data);
    assert_eq!(multipart_bytes(&bytes), Ok(()));
}

/// Every seed of `fuzz/seeds/multipart/` (and every crash a fuzzer found, once
/// it is copied there) through its harness, in `cargo test`.
#[test]
fn fuzz_seeds_replay() {
    let seeds = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/multipart");
    let mut replayed = 0;
    for entry in std::fs::read_dir(&seeds).unwrap() {
        let path = entry.unwrap().path();
        let data = std::fs::read(&path).unwrap();
        assert_eq!(multipart_bytes(&data), Ok(()), "{}", path.display());
        // A seed is a stream that gives pictures, not one refused at its first byte.
        let (head, stream) = data.split_at(3);
        let boundary =
            [None, Some("frame"), Some("--myboundary"), Some("video boundary--"), Some("a")][usize::from(head[0] % 5)];
        let max = 64 * (usize::from(head[1]) + 1);
        assert!(!read(boundary, max, usize::MAX, stream).unwrap().is_empty(), "{} gives no picture", path.display());
        replayed += 1;
    }
    assert!(replayed >= 5, "only {replayed} seeds under {}", seeds.display());
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    /// Random bytes, any boundary, any bound, any cut.
    #[test]
    fn random_streams(
        data in prop::collection::vec(any::<u8>(), 0..3000),
        boundary in prop::sample::select(vec![None, Some("frame"), Some("--x"), Some("a b--")]),
        max in 1usize..2000,
        chunk in 1usize..600,
    ) {
        prop_assert_eq!(multipart(boundary, max, chunk, &data), Ok(()));
    }

    /// Streams shaped like a camera's, with delimiters that do and do not match.
    #[test]
    fn plausible_streams(
        data in stream(),
        boundary in prop::sample::select(vec![None, Some("frame"), Some("--frame")]),
        max in 1usize..400,
        chunk in 1usize..200,
    ) {
        prop_assert_eq!(multipart(boundary, max, chunk, &data), Ok(()));
    }

    /// The byte-driven entry point the fuzzer uses.
    #[test]
    fn fuzzer_entry(data in prop::collection::vec(any::<u8>(), 0..3000)) {
        prop_assert_eq!(multipart_bytes(&data), Ok(()));
    }
}

/// What an origin might say, close enough to a real answer to get past the
/// head: a status, headers (lengths, ranges, cookies), a body that is cut,
/// extended or chunked wrongly.
fn answer() -> impl Strategy<Value = Vec<u8>> {
    let head = (
        prop::sample::select(vec![
            "200 OK",
            "206 Partial Content",
            "304 Not Modified",
            "404 X",
            "416 X",
            "302 Found",
            "500 X",
        ]),
        prop::sample::select(vec![
            "Content-Length: 5",
            "Content-Length: 9999999999",
            "Content-Length: 5\r\nContent-Length: 6",
            "Transfer-Encoding: chunked",
            "Content-Range: bytes 2-5/10",
            "Content-Range: bytes */10\r\nContent-Length: 0",
            "Content-Range: bytes 9-2/10",
            "Set-Cookie: a=1; Path=/; Max-Age=5",
            "Set-Cookie: s=1; Secure; Domain=example",
            "Location: /elsewhere\r\nContent-Length: 0",
            "",
        ]),
        prop::collection::vec(any::<u8>(), 0..64),
        prop::sample::select(vec!["", "3\r\nabc\r\n0\r\n\r\n", "FFFFFFFFFFFFFFFFF\r\nx", "zz\r\n", "5\r\n12345\r\n"]),
    );
    head.prop_map(|(status, header, body, chunked)| {
        let mut out = format!("HTTP/1.1 {status}\r\n{header}\r\n\r\n").into_bytes();
        out.extend_from_slice(chunked.as_bytes());
        out.extend_from_slice(&body);
        out
    })
}

#[test]
fn the_hls_harness_reads_a_valid_answer() {
    let mut data = vec![3, 1, 0];
    data.extend_from_slice(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\n12345");
    hls_http_head_bytes(&data).unwrap();
    let mut chunked = vec![0, 2, 1];
    chunked.extend_from_slice(
        b"HTTP/1.1 206 X\r\nTransfer-Encoding: chunked\r\nContent-Range: bytes 2-5/10\r\n\r\n4\r\n2345\r\n0\r\n\r\n",
    );
    hls_http_head_bytes(&chunked).unwrap();
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases() / 10))]

    #[test]
    fn any_bytes_keep_the_hls_readers_bounds(data in prop::collection::vec(any::<u8>(), 0..400)) {
        prop_assert_eq!(hls_http_head_bytes(&data), Ok(()));
    }

    #[test]
    fn answers_close_to_real_ones_keep_the_hls_readers_bounds(
        head in (any::<u8>(), any::<u8>(), any::<u8>()),
        wire in answer(),
    ) {
        let mut data = vec![head.0, head.1, head.2];
        data.extend_from_slice(&wire);
        prop_assert_eq!(hls_http_head_bytes(&data), Ok(()));
    }

    #[test]
    fn text_lines_keep_the_jar_and_the_range_parser_bounds(lines in prop::collection::vec("[ -~]{0,80}", 0..40)) {
        let mut data = vec![0, 0, 0];
        data.extend_from_slice(lines.join("\n").as_bytes());
        prop_assert_eq!(hls_http_head_bytes(&data), Ok(()));
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases() / 10))]

    #[test]
    fn any_bytes_keep_the_address_policys_decisions_consistent(data in prop::collection::vec(any::<u8>(), 0..160)) {
        prop_assert_eq!(hls_target_bytes(&data), Ok(()));
    }

    #[test]
    fn every_spelling_of_an_address_keeps_its_class(
        head in prop::collection::vec(any::<u8>(), 21),
        text in "[0-9a-fxA-FX.:\\[\\]]{1,40}",
    ) {
        let mut data = head;
        data.extend_from_slice(text.as_bytes());
        prop_assert_eq!(hls_target_bytes(&data), Ok(()));
    }
}

/// Spellings of loopback and of the metadata address, and the policy's own
/// listener, go through the harness.
#[test]
fn the_address_policys_known_cases_pass_the_harness() {
    for (v4, text, flags) in [
        ([127, 0, 0, 1], "2130706433", 0u8),
        ([169, 254, 169, 254], "0xa9.0xfe.0xa9.0xfe", 1),
        ([10, 0, 0, 1], "[::ffff:7f00:1]", 2),
        ([0, 0, 0, 0], "localhost.", 3),
        ([8, 8, 8, 8], "ｌｏｃａｌｈｏｓｔ", 0),
    ] {
        let mut data = vec![0u8; 16];
        data.extend_from_slice(&v4);
        data.push(flags);
        data.extend_from_slice(text.as_bytes());
        hls_target_bytes(&data).unwrap();
    }
}

/// Every seed of `fuzz/seeds/hls_http_head/` passes the harness.
#[test]
fn hls_seeds_replay() {
    let seeds = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/hls_http_head");
    let mut replayed = 0;
    for entry in std::fs::read_dir(&seeds).unwrap() {
        let path = entry.unwrap().path();
        let data = std::fs::read(&path).unwrap();
        assert_eq!(hls_http_head_bytes(&data), Ok(()), "{}", path.display());
        replayed += 1;
    }
    assert!(replayed >= 7, "only {replayed} seeds under {}", seeds.display());
}
