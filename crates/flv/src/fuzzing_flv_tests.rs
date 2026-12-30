//! The harness of `fuzz/fuzz_targets/flv_tags.rs` on stable, under proptest,
//! and its committed seeds.

use proptest::prelude::*;

use crate::fuzzing::{Said, flv_bytes, read_in_pieces};

/// Cases per property: 1000 in `cargo test`, more with
/// `OXRTC_PROPTEST_CASES=200000` (see `fuzz/README.md`).
fn cases() -> u32 {
    std::env::var("OXRTC_PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(1000)
}

/// A tag body close to what the reader takes, or anything.
fn body() -> impl Strategy<Value = (u8, Vec<u8>)> {
    let avc_header = vec![0x17, 0, 0, 0, 0, 1, 0x64, 0, 31, 0xFF, 0xE1, 0, 2, 0x67, 1, 1, 0, 2, 0x68, 2];
    let short_prefix = vec![0x17, 0, 0, 0, 0, 1, 0x64, 0, 31, 0xFC, 0xE1, 0, 2, 0x67, 9, 1, 0, 2, 0x68, 2];
    let hevc_header = {
        let mut record = vec![0x90, b'h', b'v', b'c', b'1', 1];
        record.extend([0; 20]);
        record.extend([0xFF, 3]);
        for kind in [32u8, 33, 34] {
            record.extend([kind, 0, 1, 0, 2, kind << 1, 1]);
        }
        record
    };
    let metadata = |video: f64, audio: f64| {
        let members = [("videocodecid", video), ("audiocodecid", audio)];
        let members = members.iter().map(|(k, v)| ((*k).to_owned(), (*v).into())).collect();
        crate::amf::write_items(&["onMetaData".into(), crate::amf::AmfValue::EcmaArray(members)]).unwrap_or_default()
    };
    let nal = prop::collection::vec(any::<u8>(), 1..6);
    let frame = (prop_oneof![Just(0x17u8), Just(0x27)], nal.clone(), 0u8..3, any::<bool>()).prop_map(
        |(first, nal, cts, one_byte)| {
            let mut out = vec![first, 1, 0, 0, cts];
            if one_byte {
                out.push(nal.len() as u8);
            } else {
                out.extend((nal.len() as u32).to_be_bytes());
            }
            out.extend(nal);
            (9u8, out)
        },
    );
    prop_oneof![
        Just((9u8, avc_header)),
        Just((9, short_prefix)),
        Just((9, hevc_header)),
        frame,
        Just((8, vec![0xAF, 0, 0x14, 0x08])),
        Just((8, vec![0xAF, 0, 0x12, 0x10])),
        nal.clone().prop_map(|data| (8, [vec![0xAF, 1], data].concat())),
        (prop_oneof![Just(0x72u8), Just(0x82), Just(0x3F), Just(0x2F), Just(0xB2)], nal)
            .prop_map(|(first, data)| (8, [vec![first], data].concat())),
        Just((8, [vec![0x2F, 0xFF, 0xFB, 0x90, 0x00], vec![0x11; 413]].concat())),
        (prop_oneof![Just(0.0), Just(7.0)], prop_oneof![Just(0.0), Just(10.0)])
            .prop_map(move |(v, a)| (18, metadata(v, a))),
        (any::<u8>(), prop::collection::vec(any::<u8>(), 0..24)),
    ]
}

/// A file of such tags, then damaged.
fn stream() -> impl Strategy<Value = Vec<u8>> {
    let tags = prop::collection::vec((body(), 0u32..20_000, any::<bool>()), 0..12);
    let damage = prop::collection::vec((any::<usize>(), any::<u8>()), 0..3);
    (any::<u8>(), tags, damage, prop::collection::vec(any::<u8>(), 6)).prop_map(|(flags, tags, damage, choose)| {
        let mut data = vec![b'F', b'L', b'V', 1, flags & 5, 0, 0, 0, 9, 0, 0, 0, 0];
        for ((kind, body), time, wild) in tags {
            let time = if wild { time.wrapping_mul(0x0004_0001) } else { time };
            let size = (body.len() as u32).to_be_bytes();
            let at = time.to_be_bytes();
            data.extend([kind, size[1], size[2], size[3], at[1], at[2], at[3], at[0], 0, 0, 0]);
            data.extend(&body);
            data.extend((body.len() as u32 + 11).to_be_bytes());
        }
        for (at, value) in damage {
            let length = data.len();
            if let Some(byte) = data.get_mut(at % length) {
                *byte = value;
            }
        }
        data.extend(choose);
        data
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    #[test]
    fn any_bytes_keep_the_readers_invariants(data in prop::collection::vec(any::<u8>(), 0..400)) {
        prop_assert_eq!(flv_bytes(&data), Ok(()));
    }

    #[test]
    fn streams_close_to_flv_keep_the_readers_invariants(data in stream()) {
        prop_assert_eq!(flv_bytes(&data), Ok(()));
    }
}

fn seeds() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/flv_tags")
}

#[test]
fn the_committed_seeds_pass_and_give_frames() {
    let (mut replayed, mut with_frames) = (0, 0);
    for entry in std::fs::read_dir(seeds()).unwrap() {
        let data = std::fs::read(entry.unwrap().path()).unwrap();
        assert_eq!(flv_bytes(&data), Ok(()));
        replayed += 1;
        let (said, _) = read_in_pieces(&data, data.len(), &crate::Limits::default());
        with_frames += usize::from(said.iter().any(|s| matches!(s, Said::Frame(..))));
    }
    assert!(replayed >= 6 && with_frames == replayed, "{replayed} seeds, {with_frames} with frames");
}
