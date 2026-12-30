//! The fuzz target's harness on stable, under proptest, and the seeds replayed.

use proptest::prelude::*;

use super::fuzz::listing_bytes;

fn cases() -> u32 {
    std::env::var("OXRTC_PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(1000)
}

/// Every seed of the fuzz target passes its harness.
#[test]
fn fuzz_seeds_replay() {
    let seeds = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/ffmpeg_caps");
    let mut replayed = 0;
    for entry in std::fs::read_dir(&seeds).unwrap() {
        let path = entry.unwrap().path();
        assert_eq!(listing_bytes(&std::fs::read(&path).unwrap()), Ok(()), "{}", path.display());
        replayed += 1;
    }
    assert!(replayed >= 10, "only {replayed} seeds under {}", seeds.display());
}

/// Whole real listings, each as the one it is and as all eight.
#[test]
fn the_real_listings_keep_the_invariants() {
    for release in ["8.0.1", "7.1.5", "6.1.1"] {
        for (which, option) in
            ["version", "encoders", "decoders", "filters", "hwaccels", "devices", "protocols", "hls"].iter().enumerate()
        {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/caps")
                .join(release)
                .join(format!("{option}.txt"));
            let text = std::fs::read(&path).unwrap();
            for first in [u8::try_from(which).unwrap(), 8] {
                let mut data = vec![first];
                data.extend_from_slice(&text);
                assert_eq!(listing_bytes(&data), Ok(()), "{release} {option}");
            }
        }
    }
}

fn listings() -> impl Strategy<Value = Vec<u8>> {
    let line = prop_oneof![
        "[T.]{1,2}[S.][C.] [a-z0-9_]{1,12} [AVN|]{1,2}->[AVN]{1,2} [ -~]{0,30}",
        "[DE ]{1,2} [a-z0-9_,]{1,16} [ -~]{0,30}",
        "libav[a-z]{1,8} +[0-9]{1,3}\\. *[0-9]{1,3}\\.[0-9]{1,3} / [ -~]{0,12}",
        "ffmpeg version [ -~]{0,40}",
        "(Input|Output|Hardware acceleration methods|Devices):",
        "  [a-z0-9_.+-]{1,10}",
        "-re|-i|-c:v|-c:a:1|libx264|-readrate_initial_burst|copy",
        "[ -~]{0,40}",
        "[\\x00-\\x7f]{0,20}",
    ];
    (0u8..10, prop::collection::vec(line, 0..40), prop::sample::select(vec!["\n", "\r\n", "\r", " "])).prop_map(
        |(which, lines, eol)| {
            let mut data = vec![which];
            data.extend_from_slice(lines.join(eol).as_bytes());
            data
        },
    )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    #[test]
    fn any_bytes_keep_the_readers_invariants(data in prop::collection::vec(any::<u8>(), 0..2000)) {
        prop_assert_eq!(listing_bytes(&data), Ok(()));
    }

    #[test]
    fn listings_close_to_ffmpegs_keep_the_invariants(data in listings()) {
        prop_assert_eq!(listing_bytes(&data), Ok(()));
    }
}
