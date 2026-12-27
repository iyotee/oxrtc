//! The environment overrides held to the registry's own samples (F22KY3 review):
//! every valid sample of every row, written the way a person would put it in a
//! variable, comes back from `OXRTC_*` as the very value the file route holds.
//! A conversion that read a value another way than the parser (a number kept as
//! text, a word whose case is changed, a list split on a comma the item holds)
//! would show here as a difference of the merged tree.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use oxrtc_api::config::keys::{self, Key, Kind};
use oxrtc_api::config::{Layer, Tree as Value, load_layers_tree_with};

/// A value as a variable would carry it; `None` when no variable can say it.
fn text_of(value: &Value) -> Option<String> {
    match value {
        Value::Bool(b) => Some(if *b { "yes" } else { "no" }.to_owned()),
        Value::Number(n) => Some(n.to_string()),
        Value::String(s) => Some(s.clone()),
        Value::Sequence(items) => {
            let parts: Option<Vec<String>> = items
                .iter()
                .map(|item| match item {
                    Value::Mapping(_) | Value::Sequence(_) => None,
                    other => text_of(other),
                })
                .collect();
            let parts = parts?;
            (!parts.iter().any(|p| p.contains(','))).then(|| parts.join(","))
        }
        _ => None,
    }
}

/// The name a placeholder takes in the registry's samples.
fn filler(path: &str, segment: &str) -> &'static str {
    match (path.split('.').next(), segment) {
        (Some("log"), _) => "webrtc",
        (Some("vendors"), _) => "ring",
        (_, "<NAME>") => "DEMO",
        _ => "demo",
    }
}

/// The variable that sets `key`, and the dotted path of what it must set.
fn variable(key: &Key) -> String {
    let mut parts = Vec::new();
    for segment in key.path.split('.') {
        if segment.starts_with('<') {
            let name = filler(key.path, segment);
            parts.push(if key.section() == "env" { name.to_owned() } else { name.to_ascii_uppercase() });
        } else if let Some(list) = segment.strip_suffix("[]") {
            parts.push(list.to_ascii_uppercase());
            parts.push("0".to_owned());
        } else {
            parts.push(segment.to_ascii_uppercase());
        }
    }
    format!("OXRTC_{}", parts.join("_"))
}

/// What a name or a list of sources of a map does not take from one variable.
fn skipped(key: &Key) -> bool {
    key.section() == "paths"
        || matches!(key.kind, Kind::Section | Kind::Records)
        || key.path.matches('<').count() > 1
        // Several sources are `_0` to `_7`; a comma never splits one.
        || (key.is_any_name() && matches!(key.kind, Kind::OneOrMany(_)))
}

#[test]
fn every_valid_sample_comes_back_from_its_variable_as_the_file_holds_it() {
    let mut tried = 0;
    let mut differences = Vec::new();
    for key in keys::all().filter(|key| !skipped(key)) {
        for value in key.kind.valid() {
            let Some(text) = text_of(&value) else { continue };
            // A credential pair or a transport list that needs its companion is held elsewhere.
            if key.path == "rtsp.transports" && text.contains("udp") {
                continue;
            }
            let file_text = key.document_text(value.clone());
            let Ok(by_file) = load_layers_tree_with(&[Layer::Inline(file_text.clone())], &[]) else { continue };
            let vars = [(variable(key), text.clone())];
            // The same file, the key overridden by the variable: the tree must not move.
            let by_env = match load_layers_tree_with(&[Layer::Inline(file_text)], &vars) {
                Ok(loaded) => loaded,
                Err(error) => {
                    differences.push(format!("{} = {text:?} -> {error}", key.path));
                    continue;
                }
            };
            tried += 1;
            // A one-or-many key is a text in the file and a list of one from a variable: the same
            // configuration. A field of a list of maps replaces the file's whole list (its other
            // fields are the variables' too), so it is no difference of the conversion.
            let same = by_env.tree == by_file.tree || format!("{:?}", by_env.config) == format!("{:?}", by_file.config);
            if !same && !key.path.contains("[]") {
                differences.push(format!("{} = {text:?}: the tree moved ({})", key.path, vars[0].0));
            }
            if by_env.warnings != by_file.warnings {
                differences.push(format!(
                    "{} = {text:?}: warnings {:?} against {:?}",
                    key.path, by_env.warnings, by_file.warnings
                ));
            }
        }
    }
    assert!(tried > 200, "only {tried} samples tried");
    assert!(differences.is_empty(), "{} differences:\n{}", differences.len(), differences.join("\n"));
}
