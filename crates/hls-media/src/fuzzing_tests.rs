//! The `cmaf_init` harness on stable, under proptest: random bytes, valid init
//! segments cut and mutated, and the committed seeds.

use proptest::prelude::*;

use super::fuzzing::{init_bytes, templates};

/// Cases per property: 1000 in `cargo test`, more for a soak run with
/// `OXRTC_PROPTEST_CASES=200000` (see `fuzz/README.md`).
fn cases() -> u32 {
    std::env::var("OXRTC_PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(1000)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    #[test]
    fn random_bytes(data in prop::collection::vec(any::<u8>(), 0..400)) {
        prop_assert_eq!(init_bytes(&data), Ok(()));
    }

    #[test]
    fn mutated_templates(
        choice in any::<u8>(),
        cut in any::<u8>(),
        flips in prop::collection::vec((any::<u16>(), any::<u8>()), 0..12),
    ) {
        let mut data = vec![choice, cut];
        for (at, xor) in flips {
            data.extend(at.to_be_bytes());
            data.push(xor);
        }
        prop_assert_eq!(init_bytes(&data), Ok(()));
    }

    #[test]
    fn a_template_with_garbage_in_a_box(at in any::<u16>(), junk in prop::collection::vec(any::<u8>(), 1..16)) {
        for mut template in templates() {
            let len = template.len();
            let from = usize::from(at) % len;
            for (i, b) in junk.iter().enumerate() {
                if let Some(slot) = template.get_mut((from + i) % len) {
                    *slot = *b;
                }
            }
            let mut data = vec![0, 255];
            data.extend(&template);
            prop_assert_eq!(init_bytes(&data), Ok(()));
        }
    }
}

/// Writes the seeds of `fuzz/seeds/cmaf_init` again: one valid init of each
/// shape, which the fuzzer's own input reads as raw bytes (the harness's first
/// check) and mutates.
#[test]
#[ignore = "writes fuzz/seeds/cmaf_init"]
fn write_seeds() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/cmaf_init");
    std::fs::create_dir_all(&dir).unwrap();
    for (n, template) in templates().into_iter().enumerate() {
        std::fs::write(dir.join(format!("init_{n}")), template).unwrap();
    }
}

#[test]
fn the_committed_seeds_pass() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/cmaf_init");
    let mut replayed = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        assert_eq!(init_bytes(&std::fs::read(&path).unwrap()), Ok(()), "{}", path.display());
        replayed += 1;
    }
    assert!(replayed >= 4, "{replayed} seeds");
}
