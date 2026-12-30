//! The `mjpeg_raw` harness under proptest, and its committed seeds.

use proptest::prelude::*;

use crate::fuzzing::mjpeg_raw;
use crate::samples;

fn cases() -> u32 {
    std::env::var("OXRTC_PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(1000)
}

/// A piece a Motion JPEG stream is made of: a picture, a part, a part of one,
/// or what has nothing to do there.
fn piece() -> impl Strategy<Value = Vec<u8>> {
    let jpeg = samples::jpeg();
    let cut = (0..jpeg.len()).prop_map(move |at| jpeg.get(..at).unwrap_or_default().to_vec());
    prop_oneof![
        Just(samples::jpeg()),
        Just(samples::mpjpeg()),
        cut,
        prop::sample::select(vec![
            b"--ffmpeg\r\n".to_vec(),
            b"--ffmpeg--\r\n".to_vec(),
            b"Content-Type: image/jpeg\r\n\r\n".to_vec(),
            b"Content-Length: 40\r\n\r\n".to_vec(),
            b"\r\n".to_vec(),
            vec![0xff, 0xd8],
            vec![0xff, 0xd9],
        ]),
        prop::collection::vec(any::<u8>(), 0..200),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    #[test]
    fn any_bytes_keep_the_readers_invariants(data in prop::collection::vec(any::<u8>(), 0..4000)) {
        prop_assert_eq!(mjpeg_raw(&data), Ok(()));
    }

    #[test]
    fn streams_of_pictures_and_parts_keep_them(
        mode in any::<u8>(),
        bound in any::<u8>(),
        pieces in prop::collection::vec(piece(), 0..24),
    ) {
        prop_assert_eq!(mjpeg_raw(&[vec![mode, bound], pieces.concat()].concat()), Ok(()));
    }
}

fn seeds() -> Vec<(&'static str, Vec<u8>)> {
    let jpeg = samples::jpeg();
    let short = jpeg.get(..jpeg.len() - 3).unwrap_or_default().to_vec();
    let unsized_part = [&b"--ffmpeg\r\nContent-Type: image/jpeg\r\n\r\n"[..], &jpeg, b"\r\n"].concat();
    vec![
        ("pictures", [vec![6u8, 40], samples::mjpeg()].concat()),
        ("junk_and_a_cut_picture", [vec![2u8, 40], vec![0x5a; 300], short, jpeg.clone(), jpeg.clone()].concat()),
        ("picture_over_the_bound", [vec![0u8, 0], jpeg].concat()),
        ("parts_with_length", [vec![9u8, 40], samples::mpjpeg(), samples::mpjpeg()].concat()),
        ("parts_without_length", [vec![5u8, 40], unsized_part.clone(), unsized_part, b"--ffmpeg--".to_vec()].concat()),
    ]
}

#[test]
fn the_committed_seeds_pass() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/mjpeg_raw");
    let found: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).collect();
    assert!(!found.is_empty(), "no seed in {}", dir.display());
    for seed in found {
        assert_eq!(mjpeg_raw(&std::fs::read(&seed).unwrap()), Ok(()), "{}", seed.display());
    }
}

#[test]
fn the_seeds_this_crate_writes_pass() {
    for (name, data) in seeds() {
        assert_eq!(mjpeg_raw(&data), Ok(()), "{name}");
    }
}

/// Writes the seeds again (`cargo test -p oxrtc-rawfmt -- --ignored write_mjpeg_seeds`).
#[test]
#[ignore = "writes fuzz/seeds"]
fn write_mjpeg_seeds() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/mjpeg_raw");
    std::fs::create_dir_all(&dir).unwrap();
    for (name, data) in seeds() {
        std::fs::write(dir.join(name), data).unwrap();
    }
}
