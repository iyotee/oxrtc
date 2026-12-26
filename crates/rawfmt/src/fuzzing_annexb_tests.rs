//! The `annexb_stream` harness under proptest, and its committed seeds.

use proptest::prelude::*;

use crate::fuzzing::annexb_stream;

fn cases() -> u32 {
    std::env::var("OXRTC_PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(1000)
}

fn hex(text: &str) -> Vec<u8> {
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap_or(0)).collect()
}

/// The pieces of a stream, as units with their start codes.
fn pieces() -> Vec<Vec<u8>> {
    let units: Vec<Vec<u8>> = vec![
        hex("6764000dacb20283f60220000003002000000641e28549"),
        hex("68ebc3cb22c0"),
        hex("40010c01ffff01600000030090000003000003003c959809"),
        hex("42010101600000030090000003000003003ca00a080f165959a4932bc05a02000007d20000ea6010"),
        hex("4401c172b46240"),
        vec![0x65, 0x88, 1, 2, 3],
        vec![0x65, 0x44, 1, 2, 3],
        vec![0x41, 0x88, 4, 5, 6],
        vec![0x41, 0x44, 4, 5, 6],
        vec![0x09, 0xf0],
        vec![0x06, 0x06, 0x03, 0x80, 0x00, 0x00, 0x80],
        vec![0x06, 0x05, 0x01, 0xaa, 0x80],
        vec![0x0e, 0x00],
        vec![0x26, 0x01, 0x80, 7, 7],
        vec![0x26, 0x01, 0x00, 7, 7],
        vec![0x02, 0x01, 0x80, 7, 7],
        vec![0x46, 0x01, 0x50],
        vec![0x4e, 0x01, 0x05, 0x01, 0xaa],
        vec![0x00],
        vec![0xff; 70],
    ];
    units
        .into_iter()
        .flat_map(|unit| {
            let four = [vec![0, 0, 0, 1], unit.clone()].concat();
            let three = [vec![0, 0, 1], unit].concat();
            [four, three]
        })
        .collect()
}

fn structured() -> impl Strategy<Value = Vec<u8>> {
    let all = pieces();
    (
        any::<u8>(),
        prop::collection::vec(0..all.len(), 0..60),
        prop::collection::vec((any::<usize>(), any::<u8>()), 0..3),
    )
        .prop_map(move |(mode, picks, flips)| {
            let mut data: Vec<u8> = picks.into_iter().flat_map(|i| all[i].clone()).collect();
            for (at, value) in flips {
                if !data.is_empty() {
                    let len = data.len();
                    data[at % len] = value;
                }
            }
            [vec![mode], data].concat()
        })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    #[test]
    fn any_bytes_keep_the_readers_invariants(data in prop::collection::vec(any::<u8>(), 0..6000)) {
        prop_assert_eq!(annexb_stream(&data), Ok(()));
    }

    #[test]
    fn streams_of_real_units_in_any_order_keep_the_readers_invariants(data in structured()) {
        prop_assert_eq!(annexb_stream(&data), Ok(()));
    }

    /// Streams that start well and are cut short or damaged in the middle.
    #[test]
    fn long_garbage_after_a_good_start_keeps_the_readers_invariants(
        mode in any::<u8>(), junk in prop::collection::vec(any::<u8>(), 0..3000)
    ) {
        let mut data = vec![mode];
        for piece in pieces().iter().take(12) {
            data.extend_from_slice(piece);
        }
        data.extend_from_slice(&junk);
        prop_assert_eq!(annexb_stream(&data), Ok(()));
    }
}

fn seeds() -> Vec<(&'static str, Vec<u8>)> {
    let all = pieces();
    // Units by number (see `pieces`), with four-byte and three-byte start codes in turn.
    let stream = |units: &[usize]| -> Vec<u8> {
        units.iter().enumerate().flat_map(|(n, unit)| all[2 * unit + n % 2].clone()).collect()
    };
    let h264 = stream(&[0, 1, 5, 6, 7, 7, 9, 7, 10, 7, 7, 0, 1, 5, 7]);
    let hevc = stream(&[2, 3, 4, 13, 14, 15, 15, 16, 15, 17, 15, 2, 3, 4, 13, 15]);
    vec![
        ("h264_gop", [vec![0u8], h264.clone()].concat()),
        ("h264_gop_cut_by_3", [vec![6u8], h264].concat()),
        ("hevc_gop", [vec![1u8], hevc.clone()].concat()),
        ("hevc_gop_cut_by_7_fps", [vec![0x0d], hevc].concat()),
    ]
}

#[test]
fn the_committed_seeds_pass() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/annexb_stream");
    let found: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).collect();
    assert!(!found.is_empty(), "no seed in {}", dir.display());
    for seed in found {
        assert_eq!(annexb_stream(&std::fs::read(&seed).unwrap()), Ok(()), "{}", seed.display());
    }
}

#[test]
fn the_seeds_this_crate_writes_pass() {
    for (name, data) in seeds() {
        assert_eq!(annexb_stream(&data), Ok(()), "{name}");
    }
}

/// Writes the seeds again (`cargo test -p oxrtc-rawfmt -- --ignored write_annexb_seeds`).
#[test]
#[ignore = "writes fuzz/seeds"]
fn write_annexb_seeds() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/annexb_stream");
    std::fs::create_dir_all(&dir).unwrap();
    for (name, data) in seeds() {
        std::fs::write(dir.join(name), data).unwrap();
    }
}
