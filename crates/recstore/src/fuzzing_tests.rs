use proptest::prelude::*;

use super::*;

/// The seeds the fuzz target starts from (`fuzz/seeds/`) hold on every run.
fn seeds(target: &str) -> Vec<Vec<u8>> {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds").join(target);
    let seeds: Vec<Vec<u8>> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{dir:?}: {e}"))
        .map(|entry| std::fs::read(entry.unwrap().path()).unwrap())
        .collect();
    assert!(!seeds.is_empty(), "no seed in {dir:?}");
    seeds
}

#[test]
fn the_seeds_hold() {
    for seed in seeds("recstore_name") {
        assert_eq!(recstore_name(&seed), Ok(()), "{:?}", String::from_utf8_lossy(&seed));
    }
    for seed in seeds("recstore_mtxi") {
        assert_eq!(recstore_mtxi(&seed), Ok(()));
    }
}

/// A seed read by the harness as a template that makes a path: were the layout
/// of the input to change, the seeds would pass while testing nothing.
#[test]
fn the_name_seeds_make_paths() {
    let made = seeds("recstore_name")
        .iter()
        .filter(|seed| {
            let text = String::from_utf8_lossy(seed.get(13..).unwrap_or_default()).into_owned();
            let mut lines = text.splitn(3, '\n');
            let (template, stream) = (lines.next().unwrap_or(""), lines.next().unwrap_or(""));
            PathTemplate::parse_for(template, Container::Fmp4, Platform::Unix)
                .is_ok_and(|t| t.encode(stream, UNIX_EPOCH, &TimeZone::UTC).is_ok())
        })
        .count();
    assert!(made >= 3, "{made} seeds make a path");
}

proptest! {
    #[test]
    fn random_bytes_keep_the_name_invariants(data in proptest::collection::vec(any::<u8>(), 0..700)) {
        prop_assert_eq!(recstore_name(&data), Ok(()));
    }

    #[test]
    fn plausible_templates_keep_the_name_invariants(
        choices in any::<[u8; 13]>(),
        template in "(/|\\./|r/)?(%path|%Y|%m|%d|%H|%M|%S|%f|%z|%s|[a-zA-Z0-9_.~ -]|CON|\\.\\.|/){0,14}",
        stream in prop_oneof!["[A-Za-z0-9_.-]{1,12}", "(CON|nul|\\.{1,3}|a\\.|COM1\\.x)"],
        below in "(2026|-|_|Z|\\+0100|[0-9]{1,6}|cam|~|\\.|/|\\.mp4){0,12}",
    ) {
        let mut data = choices.to_vec();
        data.extend_from_slice(format!("{template}\n{stream}\n{below}").as_bytes());
        prop_assert_eq!(recstore_name(&data), Ok(()));
        // The same with a template that holds all it must, so that a path is
        // made often.
        let mut data = choices.to_vec();
        data.extend_from_slice(format!("{template}/%path/%s%f\n{stream}\n{below}").as_bytes());
        prop_assert_eq!(recstore_name(&data), Ok(()));
    }

    #[test]
    fn random_bytes_keep_the_box_invariants(data in proptest::collection::vec(any::<u8>(), 0..200)) {
        prop_assert_eq!(recstore_mtxi(&data), Ok(()));
    }

    #[test]
    fn box_trees_keep_the_box_invariants(
        boxes in proptest::collection::vec(
            (prop_oneof![Just(*b"moov"), Just(*b"udta"), Just(*b"mtxi"), Just(*b"free")], 0u32..80, any::<bool>()),
            0..8,
        ),
        tail in proptest::collection::vec(any::<u8>(), 0..64),
    ) {
        // Nested or beside each other, with sizes that may lie.
        let mut data = tail.clone();
        for (kind, size, nest) in boxes {
            let length = u32::try_from(data.len()).unwrap() + 8;
            let mut next = (if nest { length } else { size }).to_be_bytes().to_vec();
            next.extend(kind);
            next.extend(&data);
            data = next;
        }
        prop_assert_eq!(recstore_mtxi(&data), Ok(()));
    }
}
