//! RFC 7386 JSON merge patch, bounded (F21G3; F21G1's patch of the whole
//! configuration reads the same function).
//!
//! A patch is hostile input: a body of 256 KiB can nest 100,000 levels or name
//! 50,000 keys. [`measure`] refuses both before anything is merged, and the
//! merge itself never recurses deeper than the patch it was measured on.

use serde_json::{Map, Value};

/// The deepest a patch may nest (objects and arrays alike).
pub(crate) const MAX_DEPTH: usize = 16;
/// The most keys and array items a patch may hold in all.
pub(crate) const MAX_NODES: usize = 4096;

/// Why a patch was refused. Never a value: only what is wrong with its shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refused {
    TooDeep,
    TooLarge,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooDeep => write!(f, "the patch nests more than {MAX_DEPTH} levels"),
            Self::TooLarge => write!(f, "the patch holds more than {MAX_NODES} keys and items"),
        }
    }
}

/// Checks `value`'s depth and size against the bounds.
pub(crate) fn measure(value: &Value) -> Result<(), Refused> {
    let mut nodes = 0usize;
    walk(value, 1, &mut nodes)
}

fn walk(value: &Value, depth: usize, nodes: &mut usize) -> Result<(), Refused> {
    if depth > MAX_DEPTH {
        return Err(Refused::TooDeep);
    }
    let children: Box<dyn Iterator<Item = &Value> + '_> = match value {
        Value::Object(map) => Box::new(map.values()),
        Value::Array(items) => Box::new(items.iter()),
        _ => return Ok(()),
    };
    for child in children {
        *nodes += 1;
        if *nodes > MAX_NODES {
            return Err(Refused::TooLarge);
        }
        walk(child, depth + 1, nodes)?;
    }
    Ok(())
}

/// `target` with `patch` merged in as RFC 7386 says: an object merges key by
/// key, `null` removes a key, anything else replaces. The patch must have
/// passed [`measure`].
pub(crate) fn apply(target: &mut Value, patch: &Value) {
    let Value::Object(changes) = patch else {
        *target = patch.clone();
        return;
    };
    if !target.is_object() {
        *target = Value::Object(Map::new());
    }
    let Value::Object(map) = target else { return };
    for (key, change) in changes {
        if change.is_null() {
            map.remove(key);
        } else {
            apply(map.entry(key.clone()).or_insert(Value::Null), change);
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn merged(target: Value, patch: Value) -> Value {
        let mut target = target;
        apply(&mut target, &patch);
        target
    }

    #[test]
    fn rfc_7386_appendix_a_examples() {
        let cases = [
            (json!({"a":"b"}), json!({"a":"c"}), json!({"a":"c"})),
            (json!({"a":"b"}), json!({"b":"c"}), json!({"a":"b","b":"c"})),
            (json!({"a":"b"}), json!({"a":null}), json!({})),
            (json!({"a":"b","b":"c"}), json!({"a":null}), json!({"b":"c"})),
            (json!({"a":["b"]}), json!({"a":"c"}), json!({"a":"c"})),
            (json!({"a":"c"}), json!({"a":["b"]}), json!({"a":["b"]})),
            (json!({"a":{"b":"c"}}), json!({"a":{"b":"d","c":null}}), json!({"a":{"b":"d"}})),
            (json!({"a":[{"b":"c"}]}), json!({"a":[1]}), json!({"a":[1]})),
            (json!(["a", "b"]), json!(["c", "d"]), json!(["c", "d"])),
            (json!({"a":"b"}), json!(["c"]), json!(["c"])),
            (json!({"a":"foo"}), json!(null), json!(null)),
            (json!({"a":"foo"}), json!("bar"), json!("bar")),
            (json!({"e":null}), json!({"a":1}), json!({"e":null,"a":1})),
            (json!([1, 2]), json!({"a":"b","c":null}), json!({"a":"b"})),
            (json!({}), json!({"a":{"bb":{"ccc":null}}}), json!({"a":{"bb":{}}})),
        ];
        for (target, patch, expected) in cases {
            assert_eq!(merged(target.clone(), patch.clone()), expected, "{target} + {patch}");
        }
    }

    #[test]
    fn depth_and_size_are_bounded() {
        let mut deep = json!(1);
        for _ in 0..MAX_DEPTH {
            deep = json!({ "a": deep });
        }
        assert_eq!(measure(&deep), Err(Refused::TooDeep), "17 levels of objects around a number");
        let mut ok = json!(1);
        for _ in 0..MAX_DEPTH - 1 {
            ok = json!({ "a": ok });
        }
        assert_eq!(measure(&ok), Ok(()));
        let wide: Map<String, Value> = (0..=MAX_NODES).map(|i| (format!("k{i}"), json!(1))).collect();
        assert_eq!(measure(&Value::Object(wide)), Err(Refused::TooLarge));
        let items = Value::Array(vec![json!(0); MAX_NODES + 1]);
        assert_eq!(measure(&items), Err(Refused::TooLarge));
    }

    #[test]
    fn a_refusal_never_carries_a_value() {
        let text = Refused::TooDeep.to_string() + &Refused::TooLarge.to_string();
        assert!(!text.contains("secret"));
    }
}
