//! The file check's harness on stable, under proptest, and its seeds replayed.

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
    let root = root().unwrap().display().to_string();
    for flags in [0u8, 1] {
        for text in [
            "a.mp4",
            "sub/c.mp4",
            "sub/../a.mp4",
            "-b.mp4",
            "sp ace.mp4",
            "100%.mp4",
            "../other/x.mp4",
            "..",
            ".",
            "",
            "  ",
            "-i x",
            "file:///etc/passwd",
            "concat:a.mp4|b.mp4",
            "a.mp4:stream",
            "NUL",
            "con.mp4",
            "MEDIA~1/a.mp4",
            r"\\?\C:\a.mp4",
            r"\\server\share\a.mp4",
            "a.mp4\n",
            "a.mp4.",
        ] {
            assert_eq!(paths_bytes(&with_flags(flags, text)), Ok(()), "{flags} {text:?}");
        }
        // Each in full under the root, and the one that names the dash file by its full path.
        for name in ["a.mp4", "sub/c.mp4", "-b.mp4", "sp ace.mp4", "100%.mp4", "sub/../a.mp4"] {
            assert_eq!(paths_bytes(&with_flags(flags, &format!("{root}/{name}"))), Ok(()), "{flags} {name}");
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    #[test]
    fn any_bytes_are_checked_without_a_panic(data in proptest::collection::vec(any::<u8>(), 0..300)) {
        prop_assert_eq!(paths_bytes(&data), Ok(()));
    }

    #[test]
    fn any_text_that_looks_like_a_path_keeps_the_invariants(
        flags in 0u8..2,
        parts in proptest::collection::vec(prop_oneof![
            Just("a.mp4".to_owned()), Just("sub".to_owned()), Just("..".to_owned()), Just(".".to_owned()),
            Just("-b.mp4".to_owned()), Just("sp ace.mp4".to_owned()), Just("c.mp4".to_owned()),
            Just("other".to_owned()), Just("x.mp4".to_owned()), Just("NUL".to_owned()), Just("a.mp4:s".to_owned()),
            "[a-zA-Z0-9~. :$%-]{0,8}",
        ], 0..6),
        absolute in any::<bool>(),
        backslash in any::<bool>(),
    ) {
        let root = root().unwrap().display().to_string();
        let joined = parts.join(if backslash { "\\" } else { "/" });
        let text = if absolute { format!("{root}/{joined}") } else { joined };
        prop_assert_eq!(paths_bytes(&with_flags(flags, &text)), Ok(()));
    }
}
