//! The credentials the key registry marks (`Key::secret`), found in a merged
//! document, so that every one of them is hidden from the logs wherever it
//! came from: a file, `-c key=value` or an `OXRTC_*` variable (F22KY3 review).
//!
//! The typed configuration names four credentials (`api.password`, `api.token`,
//! `rtsp.password` and the ICE servers'); a credential of a section added later
//! (`metrics.token`, `hass.token`, `onvif.password`, the hook URLs) would have
//! stayed readable in a message that quotes it. The registry is the list: a row
//! with `secret: true` and the kind `Text` is a bare credential. The others
//! are not registered: a PEM or a path (`tls_key`) would hide a path from the
//! log, and an address that may carry a credential (a stream's source, a hook's
//! URL) is masked by its shape, userinfo and query only, so that the log still
//! shows its scheme, host and port (registering the whole address would turn a
//! stream's `url` into `***` everywhere).

use serde_norway::Value;

use super::keys::{self, Kind};

/// The text values of every secret row of the registry found in `tree`.
pub(super) fn values(tree: &Value) -> Vec<String> {
    let mut found = Vec::new();
    for key in keys::all().filter(|key| key.secret && key.kind == Kind::Text) {
        let segments: Vec<&str> = key.path.split('.').collect();
        walk(tree, &segments, &mut found);
    }
    found.sort();
    found.dedup();
    found
}

/// Follows `rest` (the segments of a row's path) from `node`: a `<name>` takes
/// every entry of a map, a `name[]` every item of a list.
fn walk(node: &Value, rest: &[&str], found: &mut Vec<String>) {
    let Some((head, tail)) = rest.split_first() else {
        leaf(node, found);
        return;
    };
    if let Some(list) = head.strip_suffix("[]") {
        if let Some(Value::Sequence(items)) = node.get(list) {
            items.iter().for_each(|item| walk(item, tail, found));
        }
    } else if head.starts_with('<') {
        if let Value::Mapping(map) = node {
            map.values().for_each(|child| walk(child, tail, found));
        }
    } else if let Some(child) = node.get(*head) {
        walk(child, tail, found);
    }
}

/// A text, or the texts of a list.
fn leaf(node: &Value, found: &mut Vec<String>) {
    match node {
        Value::String(text) if !text.trim().is_empty() => found.push(text.trim().to_owned()),
        Value::Sequence(items) => items.iter().for_each(|item| leaf(item, found)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(text: &str) -> Value {
        serde_norway::from_str(text).unwrap_or(Value::Null)
    }

    #[test]
    fn a_credential_of_any_section_is_found_wherever_the_row_puts_it() {
        let found = values(&tree(
            "metrics: {token: tok-metrics}\nhass: {token: tok-hass}\nonvif: {password: pw-onvif}\n\
             hooks: {endpoints: {a: {url: 'http://h.example/x?k=1'}, b: {url: 'http://h.example/y'}}}\n\
             api: {listen: ':1984', tls_key: certs/key.pem}\nstreams: {cam: 'rtsp://u:p@10.0.0.2/x'}\n",
        ));
        for want in ["tok-metrics", "tok-hass", "pw-onvif"] {
            assert!(found.iter().any(|v| v == want), "{want} in {found:?}");
        }
        assert!(
            !found.iter().any(|v| v.contains("h.example") || v.contains("10.0.0.2")),
            "an address is masked by its shape: {found:?}"
        );
        assert!(!found.iter().any(|v| v.contains("key.pem")), "a path is no credential: {found:?}");
        assert!(!found.iter().any(|v| v == ":1984"));
    }

    #[test]
    fn a_load_registers_what_a_file_holds_too() {
        use crate::config::{Layer, load_layers_tree_with};
        let token = "file-metrics-token-ky3-review-77aa";
        let text = format!("{{metrics: {{token: {token}}}}}");
        load_layers_tree_with(&[Layer::Inline(text)], &[]).unwrap_or_else(|e| panic!("{e}"));
        let line = format!("config: {token}");
        let shown = oxrtc_core::secret_values::scrub_values(&line);
        assert!(!shown.contains(token), "{shown}");
    }

    #[test]
    fn a_missing_or_empty_credential_registers_nothing() {
        assert!(values(&tree("{}")).is_empty());
        assert!(values(&tree("metrics: {token: '  '}\nhooks: {endpoints: 3}")).is_empty());
    }
}
