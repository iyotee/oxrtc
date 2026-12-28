#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]
//! The fuzz target's harness on stable, under proptest, and the seeds replayed.

use proptest::prelude::*;

use super::y4m_bytes;

fn cases() -> u32 {
    std::env::var("OXRTC_PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(1000)
}

/// Every seed of the fuzz target passes its harness.
#[test]
fn fuzz_seeds_replay() {
    let seeds = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/y4m_header");
    let mut replayed = 0;
    for entry in std::fs::read_dir(&seeds).unwrap() {
        let path = entry.unwrap().path();
        assert_eq!(y4m_bytes(&std::fs::read(&path).unwrap()), Ok(()), "{}", path.display());
        replayed += 1;
    }
    assert!(replayed >= 10, "only {replayed} seeds under {}", seeds.display());
}

/// A file close to what FFmpeg writes: a header of tags, then frames, with a
/// byte or two changed.
fn near_file() -> impl Strategy<Value = Vec<u8>> {
    let tag = prop::sample::select(vec![
        " W4",
        " H4",
        " W2",
        " H2",
        " F15:1",
        " F25:0",
        " Ip",
        " A1:1",
        " Cmono",
        " C420jpeg",
        " C444",
        " C422",
        " C420p10",
        " Cmono16",
        " XYSCSS=420JPEG",
        " W0",
        " H99999",
        " Cx",
        "W4",
        " ",
        "\u{e9}",
    ]);
    let frame = prop::sample::select(vec!["FRAME\n", "FRAME Ixyz\n", "FRAMX\n", "FRAME", "\n", "1234", "12345678"]);
    (any::<u8>(), prop::collection::vec(tag, 0..8), any::<bool>(), prop::collection::vec(frame, 0..8)).prop_map(
        |(cut, tags, newline, frames)| {
            let mut bytes = vec![cut];
            bytes.extend_from_slice(b"YUV4MPEG2");
            for tag in tags {
                bytes.extend_from_slice(tag.as_bytes());
            }
            if newline {
                bytes.push(b'\n');
            }
            for frame in frames {
                bytes.extend_from_slice(frame.as_bytes());
            }
            bytes
        },
    )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    #[test]
    fn any_bytes_keep_the_readers_invariants(data in prop::collection::vec(any::<u8>(), 0..400)) {
        prop_assert_eq!(y4m_bytes(&data), Ok(()));
    }

    #[test]
    fn files_close_to_ffmpegs_keep_the_invariants(data in near_file()) {
        prop_assert_eq!(y4m_bytes(&data), Ok(()));
    }
}
