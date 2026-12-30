//! The `cmaf_segment` harness on stable, under proptest: random bytes, valid
//! segments cut and mutated, a cut at every byte, and the committed seeds.

use proptest::prelude::*;

use super::fuzzing_segment::{segment_bytes, templates};

fn cases() -> u32 {
    std::env::var("OXRTC_PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(1000)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    #[test]
    fn random_bytes(data in prop::collection::vec(any::<u8>(), 0..600)) {
        prop_assert_eq!(segment_bytes(&data), Ok(()));
    }

    #[test]
    fn mutated_templates(
        choice in any::<u8>(),
        cut in any::<u8>(),
        flips in prop::collection::vec((any::<u16>(), any::<u8>()), 0..16),
    ) {
        let mut data = vec![choice, cut];
        for (at, xor) in flips {
            data.extend(at.to_be_bytes());
            data.push(xor);
        }
        prop_assert_eq!(segment_bytes(&data), Ok(()));
    }

    #[test]
    fn a_template_with_garbage_in_it(at in any::<u16>(), junk in prop::collection::vec(any::<u8>(), 1..16)) {
        for (n, (_, template)) in templates().into_iter().enumerate() {
            let mut template = template;
            let len = template.len();
            let from = usize::from(at) % len;
            for (i, b) in junk.iter().enumerate() {
                if let Some(slot) = template.get_mut((from + i) % len) {
                    *slot = *b;
                }
            }
            let mut data = vec![u8::try_from(n).unwrap_or(0), 255];
            data.extend(&template);
            prop_assert_eq!(segment_bytes(&data), Ok(()));
            prop_assert_eq!(segment_bytes(&template), Ok(()));
        }
    }
}

#[test]
fn every_template_cut_at_every_byte() {
    for (n, (_, template)) in templates().into_iter().enumerate() {
        for cut in 0..=template.len() {
            let keep = (cut * 255).div_ceil(template.len().max(1)).min(255);
            let data =
                [vec![u8::try_from(n).unwrap_or(0), u8::try_from(keep).unwrap_or(255)], template.clone()].concat();
            assert_eq!(segment_bytes(&data), Ok(()), "template {n} cut {cut}");
            assert_eq!(segment_bytes(&template[..cut]), Ok(()), "template {n} raw cut {cut}");
        }
    }
}

/// Writes the seeds of `fuzz/seeds/cmaf_segment` again: one valid segment of
/// each shape, which the harness reads as raw bytes and mutates.
#[test]
#[ignore = "writes fuzz/seeds/cmaf_segment"]
fn write_seeds() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/cmaf_segment");
    std::fs::create_dir_all(&dir).unwrap();
    for (n, (_, template)) in templates().into_iter().enumerate() {
        std::fs::write(dir.join(format!("segment_{n}")), template).unwrap();
    }
}

#[test]
fn the_committed_seeds_pass() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/cmaf_segment");
    let mut replayed = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        assert_eq!(segment_bytes(&std::fs::read(&path).unwrap()), Ok(()), "{}", path.display());
        replayed += 1;
    }
    assert!(replayed >= 5, "{replayed} seeds");
}
