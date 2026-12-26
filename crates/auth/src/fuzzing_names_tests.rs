//! The two harnesses on stable, under proptest, and the committed seeds.

use proptest::prelude::*;

use super::*;

fn cases() -> u32 {
    std::env::var("OXRTC_PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(1000)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    #[test]
    fn cidr_random_bytes(data in prop::collection::vec(any::<u8>(), 0..600)) {
        prop_assert_eq!(cidr(&data), Ok(()));
    }

    #[test]
    fn cidr_as_written(entries in prop::collection::vec("[0-9a-fA-F:./]{0,50}", 0..80)) {
        prop_assert_eq!(cidr(entries.join("\n").as_bytes()), Ok(()));
    }

    #[test]
    fn config_random_bytes(data in prop::collection::vec(any::<u8>(), 0..600)) {
        prop_assert_eq!(config(&data), Ok(()));
    }

    #[test]
    fn config_as_written(
        user in "[a-z]{1,8}", pass in "[a-zA-Z0-9]{9,20}", action in "[a-z]{3,9}", path in "[a-z~*^$()|]{0,12}",
        ips in "[0-9./:a-f]{0,18}",
    ) {
        let text = format!("auth:\n  users:\n    - {{user: {user}, pass: {pass}, ips: [\"{ips}\"], permissions: [{{action: {action}, path: \"{path}\"}}]}}\n");
        prop_assert_eq!(config(text.as_bytes()), Ok(()));
    }

    #[test]
    fn pattern_random_bytes(data in prop::collection::vec(any::<u8>(), 0..400)) {
        prop_assert_eq!(pattern(&data), Ok(()));
    }

    #[test]
    fn pattern_as_written(text in "[~a-c*()|+?.^$\\[\\]0-9/-]{0,40}", name in "[a-c/0-9]{0,30}") {
        prop_assert_eq!(pattern(format!("{text}\0{name}").as_bytes()), Ok(()));
    }
}

fn replay(target: &str, run: fn(&[u8]) -> Result<(), String>) -> usize {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds").join(target);
    let mut replayed = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        assert_eq!(run(&std::fs::read(&path).unwrap()), Ok(()), "{}", path.display());
        replayed += 1;
    }
    replayed
}

#[test]
fn the_committed_seeds_pass() {
    assert!(replay("auth_cidr", cidr) >= 6);
    assert!(replay("auth_pattern", pattern) >= 8);
    assert!(replay("auth_config", config) >= 6);
}
