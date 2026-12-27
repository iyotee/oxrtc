//! The harness of the `config_expand` fuzz target (F22LD2).

use serde_norway::Value;

use crate::config::key_paths::leaves;
use crate::config::{ExpandContext, MAX_EXPRESSIONS, expand, expression_at};

/// Most values taken from the input, and the longest one.
const MAX_VALUES: usize = 8;
const MAX_VALUE_BYTES: usize = 96;

/// A text where nothing but a marker would stand for an expression.
const MARKER: &str = "xqzx";

/// The variable table of the input: `V<i>` is value `i`, any other name is
/// one of the values by a sum of its bytes, none when the table is empty.
fn context(values: Vec<String>) -> ExpandContext {
    ExpandContext::new(
        None,
        Box::new(move |name| {
            if values.is_empty() {
                return None;
            }
            let at = match name.strip_prefix('V').and_then(|n| n.parse::<usize>().ok()) {
                Some(i) => i,
                None => name.bytes().map(usize::from).sum(),
            };
            values.get(at % values.len()).cloned()
        }),
    )
    .checking()
}

/// `text` with every expression replaced by a marker, and whether one of
/// them follows an anchor, an alias or a tag (where a value makes a name).
fn skeleton(text: &str) -> (String, bool) {
    let mut out = String::with_capacity(text.len());
    let (mut at, mut named, mut count) = (0, false, 0);
    while let Some(rest) = text.get(at..) {
        let Some(c) = rest.chars().next() else { break };
        if c == '$'
            && let Some(found) = expression_at(text, at)
        {
            named |= matches!(out.chars().last(), Some('&' | '*' | '!'));
            out.push_str(&format!("{MARKER}{count}"));
            count += 1;
            at = found.end;
            continue;
        }
        out.push(c);
        at += c.len_utf8();
    }
    (out, named)
}

/// Whether a key of the tree, at any depth, holds the marker.
fn marked_key(tree: &Value) -> bool {
    match tree {
        Value::Mapping(map) => map.iter().any(|(k, v)| k.as_str().is_some_and(|k| k.contains(MARKER)) || marked_key(v)),
        Value::Sequence(items) => items.iter().any(marked_key),
        _ => false,
    }
}

/// Whether a scalar read from a document is `value` as the operator wrote it:
/// the same text, or the same scalar typed (a number stays a number).
fn is_value(read: &Value, value: &str, quoted: bool) -> bool {
    match read {
        Value::String(s) => s == value,
        other => !quoted && serde_norway::from_str::<Value>(value).ok().as_ref() == Some(other),
    }
}

/// One value in each place a scalar can stand: read back as itself, and no
/// key added or lost.
fn probe(index: usize, value: &str) -> Result<(), String> {
    let name = format!("V{index}");
    let cases: [(String, &str, bool); 8] = [
        (format!("k: ${{{name}}}\nafter: kept\n"), "k", false),
        (format!("k: \"${{{name}}}\"\nafter: kept\n"), "k", true),
        (format!("k: '${{{name}}}'\nafter: kept\n"), "k", true),
        (format!("k: [${{{name}}}, z]\nafter: kept\n"), "k.0", false),
        (format!("k: {{m: ${{{name}}}}}\nafter: kept\n"), "k.m", false),
        (format!("k: pre-${{{name}}}-post\nafter: kept\n"), "k", true),
        (format!("k: |\n  ${{{name}}}\nafter: kept\n"), "k", true),
        (format!("${{{name}}}: 1\nafter: kept\n"), "", false),
    ];
    for (text, at, quoted) in cases {
        let Ok(done) = expand(&text, &context(vec![value.to_owned(); index + 1])) else { continue };
        let tree = serde_norway::from_str::<Value>(&done.text)
            .map_err(|e| format!("the value {value:?} makes {text:?} unreadable: {e}"))?;
        let Value::Mapping(top) = &tree else { return Err(format!("{text:?} with {value:?} is no map")) };
        if top.len() != 2 || !top.contains_key("after") {
            return Err(format!("{text:?} with {value:?} changed the keys: {top:?}"));
        }
        if at.is_empty() {
            continue;
        }
        let read = at.split('.').try_fold(&tree, |t, key| match key.parse::<usize>() {
            Ok(i) => t.get(i),
            Err(_) => t.get(key),
        });
        let read = read.ok_or_else(|| format!("{text:?} with {value:?}: nothing at {at}"))?;
        let expected = if text.contains("pre-") {
            format!("pre-{value}-post")
        } else if text.contains('|') {
            // A block scalar keeps its line break and takes a value's own.
            format!("{value}\n")
        } else {
            value.to_owned()
        };
        let whole = !text.contains("pre-") && !text.contains('|');
        let ok = if whole { is_value(read, value, quoted) } else { read.as_str() == Some(expected.as_str()) };
        let blank = value.trim().is_empty();
        if !ok && !(text.contains('|') && (blank || value.contains('\n') || value.starts_with(' '))) {
            return Err(format!("{text:?} with {value:?} reads {read:?}"));
        }
    }
    Ok(())
}

/// The bytes before the first NUL are a configuration text, each part after
/// one is a value for a variable: the expansion never panics and stays
/// bounded; a text without `${` comes back as it was; when the text with
/// each expression replaced by a marker and the expanded text both parse,
/// they hold the same key paths (a text whose expression stands in a key
/// makes its own key, so it is left out); and a value read in each place a
/// scalar can stand is that value, with no key added.
pub fn config_expand(data: &[u8]) -> Result<(), String> {
    let mut parts = data.split(|b| *b == 0);
    let Some(Ok(text)) = parts.next().map(std::str::from_utf8) else { return Ok(()) };
    let values: Vec<String> = parts
        .take(MAX_VALUES)
        .filter_map(|v| std::str::from_utf8(v).ok())
        .map(|v| v.chars().take(MAX_VALUE_BYTES).collect())
        .collect();
    for (index, value) in values.iter().enumerate() {
        probe(index, value)?;
    }
    let Ok(done) = expand(text, &context(values)) else { return Ok(()) };
    if done.text.len() > crate::config::MAX_EXPANDED_BYTES {
        return Err(format!("{} bytes of expanded text", done.text.len()));
    }
    if !text.contains("${") {
        return if done.text == text { Ok(()) } else { Err("a text without an expression changed".into()) };
    }
    if text.matches("${").count() > MAX_EXPRESSIONS {
        return Err("more expressions than the limit were expanded".into());
    }
    let left = done.warnings.iter().any(|w| w.contains("is not set") || w.contains("not a name"));
    let (marked, named) = skeleton(text);
    if left || named {
        return Ok(());
    }
    let (Ok(before), Ok(after)) =
        (serde_norway::from_str::<Value>(&marked), serde_norway::from_str::<Value>(&done.text))
    else {
        return Ok(());
    };
    if marked_key(&before) {
        return Ok(());
    }
    let paths = |tree: &Value| leaves(tree).into_keys().collect::<Vec<_>>();
    if paths(&before) == paths(&after) {
        Ok(())
    } else {
        Err(format!("the key paths changed: {:?} became {:?}", paths(&before), paths(&after)))
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn cases() -> u32 {
        std::env::var("PROPTEST_CASES").ok().and_then(|n| n.parse().ok()).unwrap_or(512)
    }

    /// A text close to a configuration file with expressions in it.
    fn document() -> impl Strategy<Value = String> {
        let expression = prop_oneof![
            Just("${V0}".to_owned()),
            Just("${V1:fallback}".to_owned()),
            Just("${V2:a:b}".to_owned()),
            Just("${V3:}".to_owned()),
        ];
        let scalar = prop_oneof![
            "[a-z0-9]{0,4}",
            expression.clone(),
            expression.clone().prop_map(|e| format!("pre-{e}-post")),
            expression.clone().prop_map(|e| format!("\"{e}\"")),
            expression.clone().prop_map(|e| format!("'{e}'")),
            expression.clone().prop_map(|e| format!("[{e}, b]")),
            expression.clone().prop_map(|e| format!("{{m: {e}}}")),
            expression.prop_map(|e| format!("rtsp://u:{e}@host/x # c")),
        ];
        let key = "[a-z]{1,4}";
        prop::collection::vec((key, scalar), 0..6)
            .prop_map(|rows| rows.iter().enumerate().map(|(i, (k, v))| format!("{k}{i}: {v}\n")).collect::<String>())
    }

    /// A value close to what breaks a document: its own structure.
    fn value() -> impl Strategy<Value = String> {
        prop_oneof![
            "[a-z0-9]{0,6}",
            "[ -~]{0,16}",
            Just("a #b".to_owned()),
            Just("x: y".to_owned()),
            Just("- item".to_owned()),
            Just("'q' \"q\"".to_owned()),
            Just("[1, 2]".to_owned()),
            Just("p@ss:w#rd 'x'".to_owned()),
            Just("  padded  ".to_owned()),
            Just("1e3".to_owned()),
            Just("true".to_owned()),
        ]
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(cases()))]

        #[test]
        fn config_expand_random_bytes(data in prop::collection::vec(any::<u8>(), 0..200)) {
            prop_assert_eq!(config_expand(&data), Ok(()));
        }

        #[test]
        fn config_expand_as_written(text in document(), values in prop::collection::vec(value(), 0..5)) {
            let mut data = text.into_bytes();
            for value in values {
                data.push(0);
                data.extend_from_slice(value.as_bytes());
            }
            prop_assert_eq!(config_expand(&data), Ok(()));
        }

        #[test]
        fn config_expand_any_text(text in "[ -~\r\n\t$%{}:]{0,160}") {
            prop_assert_eq!(config_expand(text.as_bytes()), Ok(()));
        }
    }

    /// The committed seeds of the `config_expand` fuzz target pass.
    #[test]
    fn config_expand_seeds_pass() {
        let seeds = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/config_expand");
        let mut replayed = 0;
        for entry in std::fs::read_dir(&seeds).unwrap() {
            let data = std::fs::read(entry.unwrap().path()).unwrap();
            assert_eq!(config_expand(&data), Ok(()));
            replayed += 1;
        }
        assert!(replayed >= 10, "only {replayed} seeds under {}", seeds.display());
    }
}
