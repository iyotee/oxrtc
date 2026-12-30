//! The proptest twins of the fuzz targets `path_pattern`, `path_template` and
//! the names of `name_bytes`, and the replay of the committed seeds.

use proptest::prelude::*;

use super::fuzzing::{builds, name_bytes, pattern_bytes, route_tail_bytes, table_bytes, target_bytes, template_bytes};

fn seeds(target: &str) -> Vec<Vec<u8>> {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds").join(target);
    let mut seeds: Vec<Vec<u8>> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| std::fs::read(entry.path()).ok())
        .collect();
    seeds.sort();
    seeds
}

#[test]
fn the_committed_seeds_pass() {
    for (target, harness) in [
        ("path_pattern", pattern_bytes as fn(&[u8]) -> Result<(), String>),
        ("path_template", template_bytes),
        ("path_table", table_bytes),
        ("rtsp_target", target_bytes),
        ("route_tail", route_tail_bytes),
    ] {
        let found = seeds(target);
        assert!(found.len() >= 4, "{target}: seeds missing");
        for seed in found {
            assert_eq!(harness(&seed), Ok(()), "{target}: {seed:?}");
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn any_bytes_keep_the_pattern_bounds(data in proptest::collection::vec(any::<u8>(), 0..300)) {
        prop_assert_eq!(pattern_bytes(&data), Ok(()));
    }

    #[test]
    fn a_simple_pattern_agrees_with_a_naive_matcher(
        pattern in "[\\^]?([a-d.][*]?){0,8}[$]?",
        name in "[a-d]{0,12}",
    ) {
        let data = [pattern.as_bytes(), b"\0", name.as_bytes()].concat();
        prop_assert_eq!(pattern_bytes(&data), Ok(()));
    }

    #[test]
    fn any_bytes_build_a_table_that_answers_as_the_linear_reading_does(
        data in proptest::collection::vec(any::<u8>(), 0..400),
    ) {
        prop_assert_eq!(table_bytes(&data), Ok(()));
    }

    #[test]
    fn any_bytes_keep_the_template_bounds(data in proptest::collection::vec(any::<u8>(), 0..400)) {
        prop_assert_eq!(template_bytes(&data), Ok(()));
    }

    #[test]
    fn a_template_of_placeholders_follows_the_highest_group_first_rule(
        template in "(rtsp://h/|[?]|[&=]|\\$G[0-9]{1,3}|\\$MTX_PATH|\\$MTX_QUERY|[a-z#]){0,24}",
        query in "[a-z0-9=&#% ]{0,40}",
        groups in proptest::collection::vec("[a-z0-9]{0,6}", 0..14),
    ) {
        let mut data = format!("{template}\0{query}\0cam/1").into_bytes();
        for group in &groups {
            data.push(0);
            data.extend_from_slice(group.as_bytes());
        }
        prop_assert_eq!(template_bytes(&data), Ok(()));
    }

    #[test]
    fn any_bytes_read_as_a_target_keep_the_name_rules(data in proptest::collection::vec(any::<u8>(), 0..96)) {
        prop_assert_eq!(target_bytes(&data), Ok(()));
    }

    #[test]
    fn a_path_of_names_escapes_and_controls_keeps_the_target_rules(
        path in "(/|[a-c]|%[0-9a-fA-F]{2}|%2[eEfF]|trackID=[0-9]{1,2}|streamid=[0-9]|\\.\\.|_publish){0,16}",
        query in "[a-z=&%0-9]{0,12}",
    ) {
        let data = format!("{path}\0{query}").into_bytes();
        prop_assert_eq!(target_bytes(&data), Ok(()));
    }

    #[test]
    fn a_web_path_of_names_and_actions_keeps_the_tail_rules(
        path in "(/|[a-c]{1,2}|\\.|\\.\\.|whip|whep|publish|index\\.m3u8|%2f){0,12}",
    ) {
        prop_assert_eq!(route_tail_bytes(path.as_bytes()), Ok(()));
        let rooted = format!("/{path}");
        prop_assert_eq!(route_tail_bytes(rooted.as_bytes()), Ok(()));
    }

    #[test]
    fn any_bytes_keep_the_name_rules(data in proptest::collection::vec(any::<u8>(), 0..64)) {
        prop_assert_eq!(name_bytes(&data), Ok(()));
    }
}

/// A generator that never builds a table tests nothing: a good share of random
/// inputs must get past the first refusal.
#[test]
fn the_table_generator_builds_a_good_share_of_its_inputs() {
    let mut state = 0x9e37_79b9_u32;
    let mut built = 0;
    for _ in 0..400 {
        let data: Vec<u8> = (0..120)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                state.to_le_bytes()[2]
            })
            .collect();
        built += usize::from(builds(&data));
    }
    assert!(built >= 100, "{built} of 400 inputs built a table");
}
