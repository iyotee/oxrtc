//! The `pcm_stream` harness under proptest, and its committed seeds.

use proptest::prelude::*;

use crate::fuzzing::pcm_stream;

fn cases() -> u32 {
    std::env::var("OXRTC_PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(1000)
}

/// A WAV header for `tag`, `bits`, `rate` and `channels`, then `size` as the data size.
fn wav(tag: u16, bits: u16, rate: u32, channels: u16, size: u32, data: &[u8]) -> Vec<u8> {
    let align = channels * bits / 8;
    let mut out = b"RIFF".to_vec();
    out.extend_from_slice(&size.wrapping_add(36).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    for half in [tag, channels] {
        out.extend_from_slice(&half.to_le_bytes());
    }
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * u32::from(align)).to_le_bytes());
    out.extend_from_slice(&align.to_le_bytes());
    out.extend_from_slice(&bits.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(data);
    out
}

fn headed() -> impl Strategy<Value = Vec<u8>> {
    let codings = prop::sample::select(vec![(1u16, 16u16), (6, 8), (7, 8), (1, 8), (3, 32), (1, 24)]);
    (
        any::<u8>(),
        codings,
        prop::sample::select(vec![8000u32, 16_000, 44_100, 48_000, 11_025]),
        1u16..4,
        prop::sample::select(vec![0u32, 100, 5000, 0xFFFF_FFFF]),
        prop::collection::vec(any::<u8>(), 0..6000),
    )
        .prop_map(|(mode, (tag, bits), rate, channels, size, data)| {
            [vec![mode | 7], wav(tag, bits, rate, channels, size, &data)].concat()
        })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    #[test]
    fn any_bytes_keep_the_readers_invariants(data in prop::collection::vec(any::<u8>(), 0..6000)) {
        prop_assert_eq!(pcm_stream(&data), Ok(()));
    }

    #[test]
    fn wav_streams_of_any_coding_keep_the_readers_invariants(data in headed()) {
        prop_assert_eq!(pcm_stream(&data), Ok(()));
    }

    #[test]
    fn raw_streams_come_back_whole(mode in 0u8..=255, data in prop::collection::vec(any::<u8>(), 0..9000)) {
        prop_assert_eq!(pcm_stream(&[vec![mode & !7], data].concat()), Ok(()));
    }
}

fn seeds() -> Vec<(&'static str, Vec<u8>)> {
    let tone: Vec<u8> = (0..4000u32).map(|i| (i * 37 % 251) as u8).collect();
    vec![
        ("wav_pcm16_8k", [vec![7u8], wav(1, 16, 8000, 1, 4000, &tone)].concat()),
        ("wav_mulaw_unknown_size", [vec![0x17], wav(7, 8, 8000, 1, 0xFFFF_FFFF, &tone)].concat()),
        ("wav_8bit_refused", [vec![7u8], wav(1, 8, 8000, 1, 4000, &tone)].concat()),
        ("raw_alaw", [vec![0u8], tone.clone()].concat()),
        ("raw_l16_stereo_48k", [vec![0x70 | 0x18 | 3], tone].concat()),
    ]
}

#[test]
fn the_committed_seeds_pass() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/pcm_stream");
    let found: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).collect();
    assert!(!found.is_empty(), "no seed in {}", dir.display());
    for seed in found {
        assert_eq!(pcm_stream(&std::fs::read(&seed).unwrap()), Ok(()), "{}", seed.display());
    }
}

#[test]
fn the_seeds_this_crate_writes_pass() {
    for (name, data) in seeds() {
        assert_eq!(pcm_stream(&data), Ok(()), "{name}");
    }
}

/// Writes the seeds again (`cargo test -p oxrtc-rawfmt -- --ignored write_pcm_seeds`).
#[test]
#[ignore = "writes fuzz/seeds"]
fn write_pcm_seeds() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/pcm_stream");
    std::fs::create_dir_all(&dir).unwrap();
    for (name, data) in seeds() {
        std::fs::write(dir.join(name), data).unwrap();
    }
}
