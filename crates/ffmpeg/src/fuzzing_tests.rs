//! The fuzz target's harness on stable, under proptest, and the seeds replayed.

use proptest::prelude::*;

use super::*;

/// Cases per property: 1000 in `cargo test`, more for a soak run with
/// `OXRTC_PROPTEST_CASES=200000` (see `fuzz/README.md`).
fn cases() -> u32 {
    std::env::var("OXRTC_PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(1000)
}

fn with_flags(flags: u8, text: &str) -> Vec<u8> {
    let mut data = vec![flags];
    data.extend_from_slice(text.as_bytes());
    data
}

#[test]
fn the_harness_accepts_what_it_must_and_refuses_what_it_must() {
    for flags in 0..32u8 {
        for text in [
            "a.wav",
            "sub/c.mp3",
            "-b.wav",
            "sp ace.wav",
            "100%.wav",
            "../a.wav",
            "http://example.com/a.mp3",
            "http://127.0.0.1/a.mp3",
            "http://example.com#@127.0.0.1/a",
            "rtsp://user:pw@10.0.0.1/s",
            "concat:a.wav|b.wav",
            "file:///etc/passwd",
            "",
            "  ",
            "-i x",
        ] {
            assert_eq!(play_input(&with_flags(flags, text)), Ok(()), "{flags:#x} {text:?}");
        }
    }
    assert_eq!(play_input(&[]), Ok(()));
}

/// Every seed of the fuzz target passes its harness.
#[test]
fn fuzz_seeds_replay() {
    let seeds = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/play_input");
    let mut replayed = 0;
    for entry in std::fs::read_dir(&seeds).unwrap() {
        let path = entry.unwrap().path();
        assert_eq!(play_input(&std::fs::read(&path).unwrap()), Ok(()), "{}", path.display());
        replayed += 1;
    }
    assert!(replayed >= 8, "only {replayed} seeds under {}", seeds.display());
}

/// A text that looks like a request's: a scheme or a path, a host in any
/// spelling, a path with traversals, and noise.
fn texts() -> impl Strategy<Value = String> {
    let scheme = prop::sample::select(vec![
        "http://",
        "https://",
        "rtsp://",
        "rtsps://",
        "HTTP://",
        "file:",
        "file://",
        "concat:",
        "pipe:",
        "data:",
        "lavfi:",
        "udp://",
        "tcp://",
        "",
        "-",
        "--",
        "./",
        "../",
        "sub/",
        "/",
        "C:\\",
        "\\\\?\\",
        "subfile,,start,0,end,0,,:",
    ]);
    let host = prop::sample::select(vec![
        "example.com",
        "127.0.0.1",
        "127.1",
        "2130706433",
        "0x7f.1",
        "0177.0.0.1",
        "[::1]",
        "[::ffff:7f00:1]",
        "localhost",
        "LOCALHOST.",
        "nas",
        "10.1.2.3:8080",
        "u:p@example.com",
        "u@127.0.0.1",
        "example.com#@127.0.0.1",
        "example.com?@127.0.0.1",
        "example.com:80@10.0.0.1",
        "169.254.169.254",
        "a.wav",
        "-b.wav",
        "sp ace.wav",
        "100%.wav",
        "sub/c.mp3",
        "[",
        "[]",
        "::",
        "",
    ]);
    let tail = prop::sample::select(vec![
        "", "/", "/a.mp3", "/a b", "?x=1", "/a\nb", "/\u{0}", "/-i", "/%00", "/..", "#frag", "/\u{e9}", "\\x",
    ]);
    (scheme, host, tail, "[ -~]{0,20}").prop_map(|(s, h, t, noise)| format!("{s}{h}{t}{noise}"))
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    #[test]
    fn any_bytes_are_classified_without_a_panic(data in prop::collection::vec(any::<u8>(), 0..300)) {
        prop_assert_eq!(play_input(&data), Ok(()));
    }

    #[test]
    fn any_text_that_looks_like_a_request_keeps_the_invariants(flags in any::<u8>(), text in texts()) {
        prop_assert_eq!(play_input(&with_flags(flags, &text)), Ok(()), "{:?}", text);
    }

    #[test]
    fn a_long_text_is_refused_or_kept_within_the_invariants(flags in any::<u8>(), text in "[a-z/.:]{4000,4200}") {
        prop_assert_eq!(play_input(&with_flags(flags, &text)), Ok(()));
    }
}
