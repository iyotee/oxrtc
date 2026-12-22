//! Which source set every leaf of the merged configuration (F22LD3).
//!
//! The merge is go2rtc's (maps key by key, anything else replaced by the later
//! piece), so a leaf's source is the LAST piece that wrote it: this module
//! replays the merge on a tree of source numbers instead of values. The paths
//! are [`key_paths`](super::key_paths)'s, a sequence is one leaf, and an empty
//! map is a leaf too, so that the table has one entry for every path
//! [`key_paths::leaves`](super::key_paths::leaves) lists.

use std::collections::BTreeMap;

use serde_norway::Value;

use super::key_paths::{child, key_text};

/// Deepest nesting followed: a YAML document nests no deeper than the parser
/// allows (128), and a table is no place to find that out by overflowing.
const MAX_DEPTH: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Node {
    /// Written by this source (counted from 1): a scalar, a sequence, `null`.
    Leaf(usize),
    /// A map, key by key; the piece that made it a map (what an empty one
    /// answers to).
    Map(usize, BTreeMap<String, Node>),
}

/// The source of each leaf of the merged document, by key path.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Provenance {
    root: BTreeMap<String, Node>,
}

impl Provenance {
    /// The table of one document read alone from source `source`.
    pub fn of(piece: &Value, source: usize) -> Self {
        let mut table = Self::default();
        table.merge(piece, source);
        table
    }

    /// Replays [`crate::config_file::merge`] of `piece` (source number
    /// `source`, from 1) over what is recorded.
    pub fn merge(&mut self, piece: &Value, source: usize) {
        if let Value::Mapping(map) = piece {
            merge_map(&mut self.root, map, source, 0);
        }
    }

    /// The source of the leaf at `path` (a path as [`key_paths::leaves`]
    /// writes it), counted from 1.
    ///
    /// [`key_paths::leaves`]: super::key_paths::leaves
    pub fn source_of(&self, path: &str) -> Option<usize> {
        self.leaves().get(path).copied()
    }

    /// Every leaf with its source, by path.
    pub fn leaves(&self) -> BTreeMap<String, usize> {
        let mut out = BTreeMap::new();
        flatten(&self.root, "", &mut out);
        out
    }
}

fn build(value: &Value, source: usize, depth: usize) -> Node {
    match value {
        Value::Mapping(map) if depth < MAX_DEPTH => {
            let mut inner = BTreeMap::new();
            merge_map(&mut inner, map, source, depth + 1);
            Node::Map(source, inner)
        }
        _ => Node::Leaf(source),
    }
}

fn merge_map(into: &mut BTreeMap<String, Node>, change: &serde_norway::Mapping, source: usize, depth: usize) {
    for (key, value) in change {
        let key = key_text(key);
        match (into.get_mut(&key), value) {
            (Some(Node::Map(_, existing)), Value::Mapping(map)) if depth < MAX_DEPTH => {
                merge_map(existing, map, source, depth + 1);
            }
            (Some(slot), _) => *slot = build(value, source, depth + 1),
            (None, _) => {
                into.insert(key, build(value, source, depth + 1));
            }
        }
    }
}

fn flatten(map: &BTreeMap<String, Node>, prefix: &str, out: &mut BTreeMap<String, usize>) {
    for (key, node) in map {
        let path = child(prefix, key);
        match node {
            Node::Leaf(source) => {
                out.insert(path, *source);
            }
            // An empty map is a leaf, as `key_paths::leaves` has it. Merging
            // `{}` into a map changes nothing, so the piece that made it one stays.
            Node::Map(source, inner) if inner.is_empty() => {
                out.insert(path, *source);
            }
            Node::Map(_, inner) => flatten(inner, &path, out),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::key_paths::leaves;

    fn y(text: &str) -> Value {
        serde_norway::from_str(text).unwrap_or(Value::Null)
    }

    fn table(pieces: &[&str]) -> (Provenance, Value) {
        let mut tree = Value::Mapping(serde_norway::Mapping::new());
        let mut provenance = Provenance::default();
        for (index, piece) in pieces.iter().enumerate() {
            let piece = y(piece);
            provenance.merge(&piece, index + 1);
            crate::config_file::merge(&mut tree, piece);
        }
        (provenance, tree)
    }

    #[test]
    fn the_last_piece_that_wrote_a_leaf_is_its_source() {
        let (p, _) = table(&["log: {level: warn}\napi: {listen: ':1'}", "log: {level: debug}", "api: {token: t}"]);
        assert_eq!(p.source_of("log.level"), Some(2));
        assert_eq!(p.source_of("api.listen"), Some(1));
        assert_eq!(p.source_of("api.token"), Some(3));
    }

    #[test]
    fn a_list_is_replaced_whole_and_a_scalar_that_becomes_a_map_loses_its_old_source() {
        let (p, _) = table(&["streams: {a: [x, y]}\nlog: warn", "streams: {a: [z]}\nlog: {level: debug}"]);
        assert_eq!(p.source_of("streams.a"), Some(2));
        assert_eq!(p.source_of("log"), None);
        assert_eq!(p.source_of("log.level"), Some(2));
    }

    #[test]
    fn a_null_replaces_and_belongs_to_its_piece() {
        let (p, _) = table(&["api: {token: t}", "api: {token: ~}"]);
        assert_eq!(p.source_of("api.token"), Some(2));
    }

    #[test]
    fn the_table_has_a_source_for_every_path_the_merged_tree_has() {
        for pieces in [
            vec!["a: {b: {c: 1}}\nl: [1, 2]", "a: {b: 2}", "a: {x: {}}\nl: {k: v}"],
            vec!["a: 1", "a: {b: 1}", "a: [1]", "a: {}"],
            vec!["x: {}", "x: {}", "x: {y: 1}"],
            vec!["\"a.b\": {\"c.d\": 1}", "\"a.b\": {e: 2}"],
        ] {
            let (p, tree) = table(&pieces);
            let have: Vec<String> = p.leaves().into_keys().collect();
            let want: Vec<String> = leaves(&tree).into_keys().collect();
            assert_eq!(have, want, "{pieces:?}");
        }
    }
}
