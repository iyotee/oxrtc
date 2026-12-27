//! The harness of `mp4_scan` on stable, under proptest: random bytes, a valid
//! file cut and damaged, and the committed seeds.

use proptest::prelude::*;

use super::*;

/// Cases per property: 1000 in `cargo test`, more for a soak run with
/// `OXRTC_PROPTEST_CASES=200000` (see `fuzz/README.md`).
fn cases() -> u32 {
    std::env::var("OXRTC_PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(1000)
}

#[test]
fn the_base_file_is_valid_and_passes() {
    let base = base_file();
    let init = Init::parse(base).unwrap();
    assert_eq!(init.tracks.len(), 2);
    let summary = summarize(base, &init).unwrap();
    assert_eq!((summary.end, summary.valid_len), (ScanEnd::Clean, base.len() as u64));
    assert!(summary.parts >= 3 && summary.samples == 48, "{summary:?}");
    assert_eq!(scan_bytes(base), Ok(()));
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    #[test]
    fn the_reader_takes_any_bytes(data in prop::collection::vec(any::<u8>(), 0..4096)) {
        prop_assert_eq!(scan_bytes(&data), Ok(()));
    }

    #[test]
    fn the_reader_takes_a_valid_file_cut_and_damaged(cut in any::<usize>(), at in any::<usize>(), value in any::<u8>()) {
        prop_assert_eq!(damaged_bytes(cut, at, value), Ok(()));
    }

    #[test]
    fn the_reader_takes_the_header_damaged(at in 0usize..600, value in any::<u8>()) {
        let mut file = base_file().to_vec();
        if let Some(byte) = file.get_mut(at) {
            *byte = value;
        }
        prop_assert_eq!(scan_bytes(&file), Ok(()));
    }
}

/// Writes the committed seeds again: `cargo test -p oxrtc-mp4 --lib write_scan_seeds -- --ignored`.
#[test]
#[ignore = "writes fuzz/seeds"]
fn write_scan_seeds() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/mp4_scan");
    std::fs::create_dir_all(&root).unwrap();
    let base = base_file();
    std::fs::write(root.join("writer_h264_pcma_gop"), base).unwrap();
    // The same, torn inside its last part.
    std::fs::write(root.join("writer_torn"), base.get(..base.len() - 40).unwrap()).unwrap();
    // A real recording of MediaMTX 1.21.3 (the S1 fixtures: 7 KB).
    let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../recstore/tests/fixtures/rec");
    let file = std::fs::read(fixtures.join("h264aac/2026-12-08_09-59-59-622291_+0100.mp4")).unwrap();
    std::fs::write(root.join("mediamtx_h264_aac"), file).unwrap();
}

#[test]
fn the_committed_seeds_pass() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/mp4_scan");
    let mut replayed = 0;
    for entry in std::fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        assert_eq!(scan_bytes(&std::fs::read(&path).unwrap()), Ok(()), "{}", path.display());
        replayed += 1;
    }
    assert!(replayed >= 3, "{replayed} seeds");
}
