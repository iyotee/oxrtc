//! The harness of the `reload_plan` fuzz target (F22RL1).

use std::collections::BTreeSet;

use serde_norway::Value;

use crate::config::key_paths::{diff, leaves, plan, under};

/// The prefix sets a plan is made for: the two a binary registers today and
/// one more made of the first top-level key of the old document, so that a
/// claim of a section the fuzzer wrote is exercised too.
fn prefix_sets(old: &Value) -> Vec<Vec<String>> {
    let first = match old {
        Value::Mapping(map) => map.keys().next().and_then(Value::as_str).map(str::to_owned),
        _ => None,
    };
    let mut sets = vec![vec!["streams".to_owned()], vec!["log.level".to_owned(), "log.format".to_owned()]];
    sets.extend(first.map(|key| vec![key]));
    sets
}

/// Two YAML documents (the bytes before and after the first NUL) as the
/// loaded tree and a candidate: the changed key paths are sorted and
/// distinct, the same set from either side, empty exactly when the leaves
/// are the same, and writing each of them from the new document into the old
/// leaves gives the new leaves; a plan puts every changed path in exactly one
/// group or in none and loses none.
pub fn reload_plan(data: &[u8]) -> Result<(), String> {
    let (old, new) = match data.iter().position(|b| *b == 0) {
        Some(at) => (data.get(..at).unwrap_or_default(), data.get(at + 1..).unwrap_or_default()),
        None => (data, &[][..]),
    };
    let (Ok(old), Ok(new)) = (std::str::from_utf8(old), std::str::from_utf8(new)) else { return Ok(()) };
    let (Ok(old), Ok(new)) = (serde_norway::from_str::<Value>(old), serde_norway::from_str::<Value>(new)) else {
        return Ok(());
    };
    let changed = diff(&old, &new);
    if !changed.is_sorted_by(|a, b| a < b) {
        return Err(format!("changed paths not sorted and distinct: {changed:?}"));
    }
    if changed.iter().collect::<BTreeSet<_>>() != diff(&new, &old).iter().collect::<BTreeSet<_>>() {
        return Err("the changed paths differ by direction".into());
    }
    if !diff(&old, &old).is_empty() {
        return Err("a document differs from itself".into());
    }
    let (before, after) = (leaves(&old), leaves(&new));
    if changed.is_empty() != (before == after) {
        return Err(format!(
            "{} changed paths for leaves that are {}",
            changed.len(),
            if before == after { "equal" } else { "not equal" }
        ));
    }
    let mut rebuilt = before.clone();
    for path in &changed {
        match after.get(path) {
            Some(value) => {
                rebuilt.insert(path.clone(), value);
            }
            None => {
                rebuilt.remove(path);
            }
        }
    }
    if rebuilt != after {
        return Err("applying the changed paths to the old leaves does not give the new ones".into());
    }
    let sets = prefix_sets(&old);
    let borrowed: Vec<Vec<&str>> = sets.iter().map(|set| set.iter().map(String::as_str).collect()).collect();
    let prefixes: Vec<&[&str]> = borrowed.iter().map(Vec::as_slice).collect();
    let made = plan(&changed, &prefixes);
    let mut seen = BTreeSet::new();
    for (index, paths) in &made.groups {
        let Some(set) = prefixes.get(*index) else { return Err(format!("a group {index} that is no component")) };
        for path in paths {
            if !set.iter().any(|prefix| under(path, prefix)) {
                return Err(format!("{path} grouped under a component that does not claim it"));
            }
            if !seen.insert(path.clone()) {
                return Err(format!("{path} in two groups"));
            }
        }
    }
    for path in &made.unclaimed {
        if prefixes.iter().any(|set| set.iter().any(|prefix| under(path, prefix))) {
            return Err(format!("{path} left unclaimed though a component claims it"));
        }
        if !seen.insert(path.clone()) {
            return Err(format!("{path} both claimed and unclaimed"));
        }
    }
    if seen != changed.iter().cloned().collect::<BTreeSet<_>>() {
        return Err("a plan loses or invents a changed path".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn cases() -> u32 {
        std::env::var("PROPTEST_CASES").ok().and_then(|n| n.parse().ok()).unwrap_or(512)
    }

    fn document() -> impl Strategy<Value = String> {
        let key =
            prop_oneof!["[a-z]{1,4}", "[a-z]{1,3}\\.[a-z]{1,3}", "\"[a-z. \\[\\]]{0,5}\"", Just("streams".to_owned())];
        let leaf = prop_oneof![
            "[a-z0-9]{0,4}",
            Just("true".to_owned()),
            Just("{}".to_owned()),
            Just("[a, b]".to_owned()),
            Just("[]".to_owned()),
            Just("~".to_owned()),
        ];
        prop::collection::vec(
            (
                key.clone(),
                prop_oneof![
                    leaf.clone(),
                    prop::collection::vec((key, leaf), 0..3).prop_map(|rows| {
                        format!("{{{}}}", rows.iter().map(|(k, v)| format!("{k}: {v}")).collect::<Vec<_>>().join(", "))
                    })
                ],
            ),
            0..6,
        )
        .prop_map(|rows| rows.iter().map(|(k, v)| format!("{k}: {v}\n")).collect::<String>())
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(cases()))]

        #[test]
        fn any_two_texts_keep_the_plan_invariants(a in "[ -~\r\n\t]{0,120}", b in "[ -~\r\n\t]{0,120}") {
            prop_assert_eq!(reload_plan(format!("{a}\0{b}").as_bytes()), Ok(()));
        }

        #[test]
        fn two_documents_as_written_keep_them(a in document(), b in document()) {
            prop_assert_eq!(reload_plan(format!("{a}\0{b}").as_bytes()), Ok(()));
            prop_assert_eq!(reload_plan(format!("{a}\0{a}").as_bytes()), Ok(()));
        }

        #[test]
        fn random_bytes_never_panic(data in prop::collection::vec(any::<u8>(), 0..200)) {
            prop_assert_eq!(reload_plan(&data), Ok(()));
        }
    }

    /// The committed seeds of the `reload_plan` fuzz target pass.
    #[test]
    fn reload_plan_seeds_pass() {
        let seeds = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/reload_plan");
        let mut replayed = 0;
        for entry in std::fs::read_dir(&seeds).unwrap() {
            let data = std::fs::read(entry.unwrap().path()).unwrap();
            assert_eq!(reload_plan(&data), Ok(()));
            replayed += 1;
        }
        assert!(replayed >= 3, "only {replayed} seeds under {}", seeds.display());
    }
}
