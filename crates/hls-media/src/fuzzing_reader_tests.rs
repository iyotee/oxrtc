//! The `hls_segment` harness on stable, under proptest: random bytes, random
//! runs of pushes, and the committed seeds.

use proptest::prelude::*;

use super::fuzzing_reader::{reader_pushes, timed};

fn cases() -> u32 {
    std::env::var("OXRTC_PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(1000)
}

/// A step: its context byte, its number and its payload.
fn pushes(steps: &[(u8, u8, Vec<u8>)]) -> Vec<u8> {
    let mut data = Vec::new();
    for (op, msn, payload) in steps {
        data.extend([*op, *msn]);
        data.extend(u16::try_from(payload.len()).unwrap_or(0).to_be_bytes());
        data.extend(payload);
    }
    data
}

/// The first map, the bytes made by the harness.
const TIMED: u8 = 0x82;

fn times(video: u64, sound: u64) -> Vec<u8> {
    [video.to_be_bytes(), sound.to_be_bytes()].concat()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    #[test]
    fn random_bytes(data in prop::collection::vec(any::<u8>(), 0..800)) {
        prop_assert_eq!(reader_pushes(&data).err(), None);
    }

    #[test]
    fn random_runs(
        steps in prop::collection::vec(
            (any::<u8>(), any::<u8>(), prop::collection::vec(any::<u8>(), 0..48)),
            1..12,
        ),
    ) {
        prop_assert_eq!(reader_pushes(&pushes(&steps)).err(), None);
    }

    #[test]
    fn any_times_in_any_order(
        steps in prop::collection::vec(
            (any::<bool>(), any::<u8>(), any::<u64>(), prop_oneof![any::<u64>(), 0..10_000_000u64]),
            1..12,
        ),
    ) {
        let steps: Vec<(u8, u8, Vec<u8>)> = steps
            .into_iter()
            .map(|(jump, msn, a, b)| (TIMED | u8::from(jump), msn, times(if jump { a } else { b }, b / 2)))
            .collect();
        prop_assert_eq!(reader_pushes(&pushes(&steps)).err(), None);
    }
}

fn seeds() -> [Vec<u8>; 4] {
    let restart = [(900_000, 480_000), (906_000, 483_200), (0, 0), (6_000, 3_200)];
    let restart: Vec<(u8, u8, Vec<u8>)> =
        restart.iter().zip(0..).map(|(&(v, a), msn)| (TIMED, msn, times(v, a))).collect();
    let announced = [(TIMED, 0, times(u64::MAX, u64::MAX)), (TIMED | 0x01, 1, times(0, 14_400))];
    let parts = [(TIMED | 0x30, 0x02, times(90, 48)), (TIMED | 0x30, 0x12, times(6_090, 3_248))];
    let template = [(0x82, 0, vec![0]), (0x82, 0x41, vec![0, 9, 1]), (0x02, 2, timed(1, 2)), (0x0A, 0x80, vec![1])];
    [pushes(&restart), pushes(&announced), pushes(&parts), pushes(&template)]
}

#[test]
fn the_seeds_read_frames_and_pass() {
    for (n, seed) in seeds().into_iter().enumerate() {
        let frames = reader_pushes(&seed).unwrap();
        assert!(frames >= 6, "seed {n}: {frames} frames");
    }
}

/// Writes the seeds of `fuzz/seeds/hls_segment` again.
#[test]
#[ignore = "writes fuzz/seeds/hls_segment"]
fn write_seeds() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/hls_segment");
    std::fs::create_dir_all(&dir).unwrap();
    for (n, seed) in seeds().into_iter().enumerate() {
        std::fs::write(dir.join(format!("run_{n}")), seed).unwrap();
    }
}

#[test]
fn the_committed_seeds_pass() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/hls_segment");
    let mut replayed = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        assert_eq!(reader_pushes(&std::fs::read(&path).unwrap()).err(), None, "{}", path.display());
        replayed += 1;
    }
    assert!(replayed >= 4, "{replayed} seeds");
}
