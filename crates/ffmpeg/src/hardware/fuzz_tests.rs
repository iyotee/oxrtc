//! The fuzz target's harness on stable, under proptest, and the seeds replayed.

use proptest::prelude::*;

use super::*;

fn cases() -> u32 {
    std::env::var("OXRTC_PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(1000)
}

/// Every seed of the fuzz target passes its harness.
#[test]
fn fuzz_seeds_replay() {
    let seeds = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/ffmpeg_encoders");
    let mut replayed = 0;
    for entry in std::fs::read_dir(&seeds).unwrap() {
        let path = entry.unwrap().path();
        assert_eq!(listing_bytes(&std::fs::read(&path).unwrap()), Ok(()), "{}", path.display());
        replayed += 1;
    }
    assert!(replayed >= 6, "only {replayed} seeds under {}", seeds.display());
}

#[test]
fn the_harness_sees_a_credential_left_in_a_reason() {
    // A reason that kept the password is an error of the harness's own check.
    let mut data = vec![1u8];
    data.extend_from_slice(b"fine\n");
    assert_eq!(listing_bytes(&data), Ok(()));
    let leaked = format!("Cannot open rtsp://admin:{SECRET}@10.0.0.9/s");
    assert!(crate::hardware::run::reason_of(leaked.as_bytes()).is_some_and(|r| !r.contains(SECRET)));
}

fn listings() -> impl Strategy<Value = Vec<u8>> {
    let line = prop_oneof![
        "[VAS.]{1,2}[F.][S.][X.][B.][D.] [a-z0-9_]{1,12} [ -~]{0,30}",
        "[ -~]{0,40}",
        "[\\x00-\\x7f]{0,20}",
    ];
    (any::<u8>(), prop::collection::vec(line, 0..30), prop::sample::select(vec!["\n", "\r\n", "\r"])).prop_map(
        |(flags, lines, eol)| {
            let mut data = vec![flags];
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
    fn listings_close_to_ffmpegs_keep_the_readers_invariants(data in listings()) {
        prop_assert_eq!(listing_bytes(&data), Ok(()));
    }
}
