//! What changed between two loaded configurations, by key path, and the
//! class that says what a reload may do about it (PLAN-F22-CONFIG.md 4.4).
//!
//! The registry (`crates/api/src/config/keys/`, stream `cfgky`) has not
//! landed yet: until it does, [`classify`] is the "table prefix to class"
//! stand-in the plan names, with entries added as the other `cfgrl` steps and
//! `cfgky` give a key's class a real applier. A path this table does not
//! name is [`ReloadClass::Restart`] - never silently ignored, never
//! half-applied (4.4's rule for an unclassified key).

use std::collections::BTreeSet;

use serde_norway::Value;

/// What a reload may do with a key whose value changed, once something
/// claims it (PLAN-F22-CONFIG.md 4.4). Every variant exists before every
/// kind of applier does, so that `cfgky` and the later `cfgrl` steps classify
/// a key by naming it here, not by growing a new enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReloadClass {
    /// Takes effect at once, nothing already running is touched
    /// (`log.*`, the API's credentials once `F22RL3` lands).
    Live,
    /// Applies to what is created from now on; what exists keeps its value
    /// (`ffmpeg.*`, the next process, once `F22RL4` lands).
    New,
    /// That listener binds the new address first, then the old one closes;
    /// only its own connections end (`api.listen`, once `F22RL5` lands). The
    /// name is the listener a report names.
    Rebind(&'static str),
    /// A registered [`super::Component`]'s `prepare`/`commit` decides. The
    /// name is [`super::Component::name`].
    Component(&'static str),
    /// No component claims it yet, or it genuinely cannot change without a
    /// restart: the reload applies everything else and reports this key
    /// "pending restart" (4.4's default for an unclassified key).
    Restart,
}

/// `path`'s class, by the prefixes `cfgrl`'s steps have wired so far. Always
/// consulted after the registered [`super::Component`]s have had the chance
/// to claim `path` themselves (a component's own [`super::Component::prefixes`]
/// take precedence over this table, which exists for the keys no component
/// claims: today, everything but `streams.*`).
pub fn classify(path: &str) -> ReloadClass {
    // No prefix is wired here yet (F22RL1): `streams.*` is claimed by the
    // streams component before this table is reached (see
    // `Engine::run`), and every other path falls through to `Restart`,
    // exactly 4.4's rule for a key nothing has classified.
    let _ = path;
    ReloadClass::Restart
}

/// Walks `value` depth first, writing one entry per leaf (a scalar, an empty
/// mapping or an empty sequence - so that a key emptied, not merely changed,
/// is still a path) into `out`, dotted for a mapping key and `[i]` for a
/// sequence index, as PLAN-F22-CONFIG.md 4.4 reads the "key path" of a
/// merged tree.
fn flatten(value: &Value, prefix: &str, out: &mut Vec<(String, Value)>) {
    match value {
        Value::Mapping(map) if !map.is_empty() => {
            for (k, v) in map {
                let key = match k.as_str() {
                    Some(k) => k.to_string(),
                    None => serde_norway::to_string(k).unwrap_or_default().trim().to_string(),
                };
                let path = if prefix.is_empty() { key } else { format!("{prefix}.{key}") };
                flatten(v, &path, out);
            }
        }
        Value::Sequence(seq) if !seq.is_empty() => {
            for (i, v) in seq.iter().enumerate() {
                flatten(v, &format!("{prefix}[{i}]"), out);
            }
        }
        _ => out.push((prefix.to_string(), value.clone())),
    }
}

/// Every leaf path of `value`, flattened once (`streams.garden[0]`,
/// `api.listen`...).
pub fn leaves(value: &Value) -> Vec<(String, Value)> {
    let mut out = Vec::new();
    flatten(value, "", &mut out);
    out
}

/// The key paths that differ between `old` and `new`: added, removed or
/// changed in value - never a value itself (4.4: "the unit of comparison is
/// the key path... not the typed `Config`", so that a section another lane
/// adds needs no code here). Sorted and deduplicated.
pub fn diff(old: &Value, new: &Value) -> Vec<String> {
    let before: std::collections::BTreeMap<String, Value> = leaves(old).into_iter().collect();
    let after: std::collections::BTreeMap<String, Value> = leaves(new).into_iter().collect();
    let mut changed = BTreeSet::new();
    for (path, value) in &after {
        if before.get(path) != Some(value) {
            changed.insert(path.clone());
        }
    }
    for path in before.keys() {
        if !after.contains_key(path) {
            changed.insert(path.clone());
        }
    }
    changed.into_iter().collect()
}

/// Whether `path` is `prefix` itself or begins a path under it
/// (`"streams"` claims `"streams.garden[0]"`, not `"streams_extra"`).
pub fn under(path: &str, prefix: &str) -> bool {
    path == prefix || path.starts_with(&format!("{prefix}."))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn y(text: &str) -> Value {
        serde_norway::from_str(text).unwrap()
    }

    #[test]
    fn a_leaf_changed_added_or_removed_is_the_diff() {
        let old = y("a: 1\nb: 2\nstreams:\n  garden: rtsp://x\n");
        let new = y("a: 1\nb: 3\nc: 4\nstreams:\n  garden: rtsp://y\n");
        assert_eq!(diff(&old, &new), vec!["b".to_string(), "c".to_string(), "streams.garden".to_string()]);
    }

    #[test]
    fn an_identical_pair_has_an_empty_diff() {
        let tree = y("a: 1\nstreams:\n  garden: [rtsp://x, rtsp://y]\n");
        assert!(diff(&tree, &tree.clone()).is_empty());
    }

    #[test]
    fn a_stream_removed_entirely_is_its_own_path_gone() {
        let old = y("streams:\n  garden: rtsp://x\n  porch: rtsp://y\n");
        let new = y("streams:\n  garden: rtsp://x\n");
        assert_eq!(diff(&old, &new), vec!["streams.porch".to_string()]);
    }

    #[test]
    fn under_claims_its_own_prefix_and_its_children_only() {
        assert!(under("streams", "streams"));
        assert!(under("streams.garden[0]", "streams"));
        assert!(!under("streams_extra", "streams"));
        assert!(!under("api.listen", "streams"));
    }

    /// Every class exists and is reachable: the enum is not grown ahead of
    /// its appliers only to warn as dead code (`cfgky` and the later `cfgrl`
    /// steps construct these in their own classify tables; this is the one
    /// place that proves each variant's shape before any of them land).
    #[test]
    fn every_reload_class_is_constructible_and_distinct() {
        let classes =
            [ReloadClass::Live, ReloadClass::New, ReloadClass::Rebind("api"), ReloadClass::Component("streams"), ReloadClass::Restart];
        for (i, a) in classes.iter().enumerate() {
            for (j, b) in classes.iter().enumerate() {
                assert_eq!(a == b, i == j, "{a:?} vs {b:?}");
            }
        }
    }

    #[test]
    fn an_unclassified_path_defaults_to_restart() {
        assert_eq!(classify("anything.not.wired"), ReloadClass::Restart);
    }
}
