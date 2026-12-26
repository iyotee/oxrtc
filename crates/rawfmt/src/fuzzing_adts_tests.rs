//! The `adts_stream` harness under proptest, and its committed seeds.

use proptest::prelude::*;

use crate::adts::AdtsReader;
use crate::fuzzing::adts_stream;
use crate::reader::{RawReader, Unit};

fn cases() -> u32 {
    std::env::var("OXRTC_PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(1000)
}

/// An ADTS frame with `payload` bytes after a header of the given fields.
fn frame(sfi: u8, channels: u8, crc: bool, payload: &[u8]) -> Vec<u8> {
    let header = if crc { 9 } else { 7 };
    let len = header + payload.len();
    let mut out = vec![
        0xff,
        0xf0 | 0x08 | u8::from(!crc),
        (1 << 6) | (sfi << 2) | (channels >> 2),
        ((channels & 3) << 6) | ((len >> 11) & 3) as u8,
        ((len >> 3) & 0xff) as u8,
        (((len & 7) << 5) | 0x1f) as u8,
        0xfc,
    ];
    out.resize(header, 0x55);
    out.extend_from_slice(payload);
    out
}

fn streams() -> impl Strategy<Value = Vec<u8>> {
    let one = (0u8..13, 1u8..8, any::<bool>(), prop::collection::vec(any::<u8>(), 0..400));
    (any::<u8>(), prop::collection::vec(one, 0..40), prop::collection::vec((any::<usize>(), any::<u8>()), 0..4))
        .prop_map(|(mode, frames, flips)| {
            let mut data: Vec<u8> = frames.iter().flat_map(|(s, c, crc, p)| frame(*s, *c, *crc, p)).collect();
            for (at, value) in flips {
                if !data.is_empty() {
                    let len = data.len();
                    data[at % len] = value;
                }
            }
            [vec![mode], data].concat()
        })
}

/// Frames of one stream, `(payload length)` each, in any cut: the reader gives
/// each payload back whole and in order, whatever the chunking.
fn same_lengths(lens: &[usize], step: usize) -> Vec<usize> {
    let bytes: Vec<u8> = lens.iter().flat_map(|n| frame(4, 2, false, &vec![0x21; *n])).collect();
    let mut reader = AdtsReader::default();
    let mut out = Vec::new();
    for piece in bytes.chunks(step) {
        reader.push(piece, &mut out).unwrap();
    }
    reader.finish(&mut out);
    out.iter().filter_map(|u| if let Unit::Frame(f) = u { Some(f.data.len()) } else { None }).collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    #[test]
    fn any_bytes_keep_the_readers_invariants(data in prop::collection::vec(any::<u8>(), 0..6000)) {
        prop_assert_eq!(adts_stream(&data), Ok(()));
    }

    #[test]
    fn streams_of_real_frames_with_flipped_bytes_keep_the_readers_invariants(data in streams()) {
        prop_assert_eq!(adts_stream(&data), Ok(()));
    }

    #[test]
    fn a_good_start_then_garbage_keeps_the_readers_invariants(
        mode in any::<u8>(), junk in prop::collection::vec(any::<u8>(), 0..3000)
    ) {
        let mut data = vec![mode];
        for n in 0..6 {
            data.extend(frame(4, 2, false, &vec![0x21; 20 + n * 5]));
        }
        data.extend_from_slice(&junk);
        prop_assert_eq!(adts_stream(&data), Ok(()));
    }

    /// Each frame's length equals its header's, and every one is read, in any cut.
    #[test]
    fn each_frames_length_is_its_headers(
        lens in prop::collection::vec(1usize..2000, 1..30), step in 1usize..3000
    ) {
        prop_assert_eq!(same_lengths(&lens, step), lens);
    }
}

fn seeds() -> Vec<(&'static str, Vec<u8>)> {
    let stream = |n: usize, sfi: u8, channels: u8, crc: bool| -> Vec<u8> {
        (0..n).flat_map(|i| frame(sfi, channels, crc, &vec![0x21; 30 + i * 11])).collect()
    };
    let changed = [stream(5, 4, 2, false), stream(5, 3, 1, false)].concat();
    let garbage = [stream(3, 4, 2, false), vec![0x13; 200], stream(4, 4, 2, false)].concat();
    vec![
        ("lc_44k_stereo", [vec![0u8], stream(8, 4, 2, false)].concat()),
        ("lc_16k_mono_crc_cut_by_5", [vec![4u8], stream(8, 8, 1, true)].concat()),
        ("rate_change", [vec![9u8], changed].concat()),
        ("garbage_in_the_middle", [vec![33u8], garbage].concat()),
    ]
}

#[test]
fn the_committed_seeds_pass() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/adts_stream");
    let found: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).collect();
    assert!(!found.is_empty(), "no seed in {}", dir.display());
    for seed in found {
        assert_eq!(adts_stream(&std::fs::read(&seed).unwrap()), Ok(()), "{}", seed.display());
    }
}

#[test]
fn the_seeds_this_crate_writes_pass() {
    for (name, data) in seeds() {
        assert_eq!(adts_stream(&data), Ok(()), "{name}");
    }
}

/// Writes the seeds again (`cargo test -p oxrtc-rawfmt -- --ignored write_adts_seeds`).
#[test]
#[ignore = "writes fuzz/seeds"]
fn write_adts_seeds() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/adts_stream");
    std::fs::create_dir_all(&dir).unwrap();
    for (name, data) in seeds() {
        std::fs::write(dir.join(name), data).unwrap();
    }
}
