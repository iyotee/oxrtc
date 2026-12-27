//! The fuzz target's harness on stable, under proptest, and the seeds replayed.

use proptest::prelude::*;

use super::fuzz::rawargs_bytes;

fn cases() -> u32 {
    std::env::var("OXRTC_PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(1000)
}

/// Every seed of the fuzz target passes its harness.
#[test]
fn fuzz_seeds_replay() {
    let seeds = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/ffmpeg_rawargs");
    let mut replayed = 0;
    for entry in std::fs::read_dir(&seeds).unwrap() {
        let path = entry.unwrap().path();
        assert_eq!(rawargs_bytes(&std::fs::read(&path).unwrap()), Ok(()), "{}", path.display());
        replayed += 1;
    }
    assert!(replayed >= 12, "only {replayed} seeds under {}", seeds.display());
}

/// A text close to what a source writes: options of the table (and a few that
/// are not), values near their types, FFmpeg's delimiters and quotes between.
fn near_valid() -> impl Strategy<Value = Vec<u8>> {
    let option = prop::sample::select(vec![
        "-c:v",
        "-c:a",
        "-g",
        "-ss",
        "-t",
        "-r",
        "-vf",
        "-af",
        "-map",
        "-b:v",
        "-s",
        "-preset",
        "-pix_fmt",
        "-an",
        "-i",
        "-f",
        "-y",
        "-timeout",
        "-user_agent",
        "-fflags",
        "-flags",
        "-level:v",
        "-ar:a",
        "-filter_complex",
        "-metadata",
        "-x265-params",
        "-re",
    ]);
    let value = prop::sample::select(vec![
        "libx264",
        "copy",
        "50",
        "00:00:20",
        "2",
        "10",
        "transpose=1",
        "scale=-2:720,hflip",
        "volume=0.5",
        "0:v:0",
        "2M",
        "640x360",
        "ultrafast",
        "yuv420p",
        "{input}",
        "{timeout}",
        "v4l2",
        "movie=/etc/passwd",
        "a b",
        "'",
        "\"",
        "-1",
        "1e3",
        "../x",
        "a,b",
        "scale=iw/2:ih",
        "pan=mono|c0=c0",
        "go2rtc/ffmpeg",
        "level=5.1:high-tier=0",
        "+nobuffer",
        "drawtext=text=a",
        "\\",
        "http://u:p@h/x",
    ]);
    (any::<u8>(), prop::collection::vec((option, value), 0..8)).prop_map(|(flags, pairs)| {
        let mut text = vec![flags & 3];
        for (o, v) in pairs {
            text.extend_from_slice(format!("{o} {v} ").as_bytes());
        }
        text
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    #[test]
    fn any_bytes_keep_the_checkers_invariants(data in prop::collection::vec(any::<u8>(), 0..200)) {
        prop_assert_eq!(rawargs_bytes(&data), Ok(()));
    }

    #[test]
    fn texts_close_to_a_source_keep_the_invariants(data in near_valid()) {
        prop_assert_eq!(rawargs_bytes(&data), Ok(()));
    }
}
