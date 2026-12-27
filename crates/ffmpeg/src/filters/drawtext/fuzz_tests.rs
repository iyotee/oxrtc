//! The fuzz target's harness on stable, under proptest, and the seeds replayed.

use proptest::prelude::*;

use super::fuzz::drawtext_bytes;

fn cases() -> u32 {
    std::env::var("OXRTC_PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(1000)
}

/// Every seed of the fuzz target passes its harness.
#[test]
fn fuzz_seeds_replay() {
    let seeds = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/ffmpeg_drawtext");
    let mut replayed = 0;
    for entry in std::fs::read_dir(&seeds).unwrap() {
        let path = entry.unwrap().path();
        assert_eq!(drawtext_bytes(&std::fs::read(&path).unwrap()), Ok(()), "{}", path.display());
        replayed += 1;
    }
    assert!(replayed >= 8, "only {replayed} seeds under {}", seeds.display());
}

/// A value close to what a source writes: options of the table (and a few that
/// are not), values near their types, FFmpeg's delimiters and quotes between.
fn near_valid() -> impl Strategy<Value = Vec<u8>> {
    let key = prop::sample::select(vec![
        "text",
        "x",
        "y",
        "fontsize",
        "fontcolor",
        "boxcolor",
        "box",
        "boxborderw",
        "text_align",
        "alpha",
        "expansion",
        "fontfile",
        "font",
        "textfile",
        "enable",
        "borderw",
        "y_align",
        "bogus",
    ]);
    let value = prop_oneof![
        "[a-zA-Z0-9 ]{0,12}",
        "[0-9]{1,4}",
        "[a-z_]{1,6}[-+*/][a-z0-9_(), ]{0,10}",
        "%\\{[a-z_]{0,10}(:[%a-zA-Z0-9 \\\\:-]{0,12})?\\}[a-z ]{0,5}",
        "[#@a-z0-9.]{0,12}",
        "[,;\\[\\]'\\\\:%{}=|]{0,6}",
        "'[ -~]{0,16}'",
    ];
    (any::<bool>(), prop::collection::vec((key, value), 0..6)).prop_map(|(fontconfig, pairs)| {
        let mut text = String::from(if fontconfig { "1" } else { "0" });
        text.push_str(&pairs.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(":"));
        text.into_bytes()
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    #[test]
    fn any_bytes_keep_the_readers_invariants(data in prop::collection::vec(any::<u8>(), 0..200)) {
        prop_assert_eq!(drawtext_bytes(&data), Ok(()));
    }

    #[test]
    fn values_close_to_a_source_keep_the_invariants(data in near_valid()) {
        prop_assert_eq!(drawtext_bytes(&data), Ok(()));
    }
}
