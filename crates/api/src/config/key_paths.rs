//! What changed between two merged configuration documents, by key path, and
//! who answers for each change (PLAN-F22-CONFIG.md 4.4, `F22RL1`).
//!
//! The unit is the KEY PATH in the merged tree, never the typed
//! [`Config`](super::Config): a section another lane adds needs no code here,
//! and an unknown key is a path like any other. A path is a dotted run of
//! mapping keys (`api.listen`, `streams.garden`); a key that holds a `.`, a
//! quote, a bracket or nothing is written between double quotes, as `-c`
//! writes it (`streams."cam.1"`), so that two different leaves never share a
//! path. A sequence is one leaf (the list is the value: `streams.garden`
//! changes when any of its sources does).
//!
//! The classification of 4.4 is carried by who claims a path: a registered
//! component claims the paths under its prefixes, and every path nobody
//! claims is "pending restart" - named, never half applied.

use std::collections::{BTreeMap, BTreeSet};

use serde_norway::Value as Tree;

/// One step of a path: `key` as it is written after a `.` (between quotes
/// when it would be read as more than one step).
pub fn segment(key: &str) -> String {
    let plain = !key.is_empty() && !key.contains(['.', '"', '[', ']', '\\']);
    if plain {
        return key.to_owned();
    }
    let mut out = String::with_capacity(key.len() + 2);
    out.push('"');
    for c in key.chars() {
        if matches!(c, '"' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

/// `prefix` and then `key`: the path of a child.
pub fn child(prefix: &str, key: &str) -> String {
    if prefix.is_empty() { segment(key) } else { format!("{prefix}.{}", segment(key)) }
}

/// A key that is not a string (`1:`, `true:`) as the text it is written
/// with: the document is a tree before the parser says whether such a key is
/// accepted, and a path must exist for it either way.
pub(super) fn key_text(key: &Tree) -> String {
    match key {
        Tree::String(s) => s.clone(),
        Tree::Bool(b) => b.to_string(),
        Tree::Number(n) => n.to_string(),
        Tree::Null => "null".to_owned(),
        other => format!("{other:?}"),
    }
}

/// Every leaf of `value`, by path: a scalar, a sequence, or an empty mapping
/// (so that a section emptied, not only changed, is still a path).
pub fn leaves(value: &Tree) -> BTreeMap<String, &Tree> {
    let mut out = BTreeMap::new();
    walk(value, "", &mut out);
    out
}

fn walk<'a>(value: &'a Tree, prefix: &str, out: &mut BTreeMap<String, &'a Tree>) {
    match value {
        Tree::Mapping(map) if !map.is_empty() => {
            for (key, inner) in map {
                walk(inner, &child(prefix, &key_text(key)), out);
            }
        }
        _ => {
            out.insert(prefix.to_owned(), value);
        }
    }
}

/// The key paths that differ between `old` and `new`: added, removed or
/// changed in value. Sorted, without a value in it.
pub fn diff(old: &Tree, new: &Tree) -> Vec<String> {
    let (before, after) = (leaves(old), leaves(new));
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

/// Whether `path` is `prefix` itself or lies under it (`streams` claims
/// `streams.garden`, not `streams_extra`; `log.level` claims only itself).
pub fn under(path: &str, prefix: &str) -> bool {
    path == prefix || path.strip_prefix(prefix).is_some_and(|rest| rest.starts_with('.'))
}

/// The changed paths, sorted by who answers for them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Plan {
    /// Per component (the index in the list of prefixes given to [`plan`]),
    /// its changed paths. A component with none is absent.
    pub groups: BTreeMap<usize, Vec<String>>,
    /// The changed paths no component claims.
    pub unclaimed: Vec<String>,
}

/// Groups `changed` by the first entry of `prefixes` (one slice of prefixes
/// per component, in registration order) that claims each path: a path goes
/// to exactly one group, or to `unclaimed`.
pub fn plan(changed: &[String], prefixes: &[&[&str]]) -> Plan {
    let mut out = Plan::default();
    for path in changed {
        match prefixes.iter().position(|set| set.iter().any(|prefix| under(path, prefix))) {
            Some(index) => out.groups.entry(index).or_default().push(path.clone()),
            None => out.unclaimed.push(path.clone()),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn y(text: &str) -> Tree {
        serde_norway::from_str(text).unwrap_or(Tree::Null)
    }

    #[test]
    fn a_leaf_changed_added_or_removed_is_the_diff() {
        let old = y("a: 1\nb: 2\nstreams:\n  garden: rtsp://x\n");
        let new = y("a: 1\nb: 3\nc: 4\nstreams:\n  garden: rtsp://y\n");
        assert_eq!(diff(&old, &new), ["b", "c", "streams.garden"]);
    }

    #[test]
    fn an_identical_pair_has_an_empty_diff() {
        let tree = y("a: 1\nstreams:\n  garden: [rtsp://x, rtsp://y]\n");
        assert!(diff(&tree, &tree.clone()).is_empty());
    }

    #[test]
    fn a_list_is_one_leaf() {
        let old = y("streams:\n  garden: [rtsp://x, rtsp://y]\n");
        let new = y("streams:\n  garden: [rtsp://x, rtsp://z]\n");
        assert_eq!(diff(&old, &new), ["streams.garden"]);
    }

    #[test]
    fn a_stream_removed_is_its_own_path_gone() {
        let old = y("streams:\n  garden: rtsp://x\n  porch: rtsp://y\n");
        let new = y("streams:\n  garden: rtsp://x\n");
        assert_eq!(diff(&old, &new), ["streams.porch"]);
    }

    #[test]
    fn a_section_emptied_is_still_a_path() {
        let old = y("streams:\n  garden: rtsp://x\n");
        let new = y("streams: {}\n");
        assert_eq!(diff(&old, &new), ["streams", "streams.garden"]);
    }

    #[test]
    fn a_key_with_a_dot_is_one_step_and_never_another_leafs_path() {
        let old = y("streams:\n  cam.1: rtsp://x\n");
        assert_eq!(leaves(&old).keys().collect::<Vec<_>>(), ["streams.\"cam.1\""]);
        let both = y("a.b: 1\na:\n  b: 2\n");
        assert_eq!(leaves(&both).len(), 2, "two leaves, two paths");
        assert_eq!(segment("cam.1"), "\"cam.1\"");
        assert_eq!(segment("say \"hi\"\\"), "\"say \\\"hi\\\"\\\\\"");
        assert_eq!(segment(""), "\"\"");
        assert_eq!(child("streams", "a b"), "streams.a b");
        assert_eq!(child("", "x"), "x");
    }

    #[test]
    fn under_claims_its_own_prefix_and_its_children_only() {
        assert!(under("streams", "streams"));
        assert!(under("streams.garden", "streams"));
        assert!(under("streams.\"a.b\"", "streams"));
        assert!(under("log.level", "log.level"));
        assert!(!under("log.levels", "log.level"));
        assert!(!under("streams_extra", "streams"));
        assert!(!under("api.listen", "streams"));
    }

    #[test]
    fn a_path_goes_to_exactly_one_group_or_none() {
        let changed: Vec<String> = ["api.listen", "log.level", "streams.a", "streams.b"].map(String::from).to_vec();
        let got = plan(&changed, &[&["streams"], &["log.level", "log.format"]]);
        assert_eq!(got.groups[&0], ["streams.a", "streams.b"]);
        assert_eq!(got.groups[&1], ["log.level"]);
        assert_eq!(got.unclaimed, ["api.listen"]);
    }

    #[test]
    fn the_first_component_to_claim_a_path_has_it() {
        let changed = vec!["streams.a".to_owned()];
        let got = plan(&changed, &[&["streams"], &["streams.a"]]);
        assert_eq!(got.groups.len(), 1);
        assert!(got.groups.contains_key(&0));
    }
}
