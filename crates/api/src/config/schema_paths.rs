//! The JSON Schema of one path of `paths:` and of `pathDefaults:`, from the
//! MediaMTX key table (`paths_keys::KEYS`, F22KY2): the table the parser, the
//! unknown-key suggestion and the page already read is the schema's source
//! too, so a key added to it is in the schema with no line here.

use serde_json::{Map, Value, json};

use super::paths_keys::{Deprecated, KEYS, KeySpec, Kind};
use super::paths_value::{MAX_FORWARDS, MAX_SOURCES, MAX_TRACKS};

const BOOL_WORDS: [&str; 12] = ["yes", "Yes", "YES", "no", "No", "NO", "on", "On", "ON", "off", "Off", "OFF"];

fn number_or_text() -> Value {
    json!({ "type": ["string", "number", "boolean"] })
}

/// The shape of a value of a path key.
fn shape(kind: Kind) -> Value {
    match kind {
        // MediaMTX's YAML 1.1 booleans, as `paths_value::parse_bool` reads them.
        Kind::Bool => json!({ "anyOf": [{ "type": "boolean" }, { "enum": BOOL_WORDS }] }),
        Kind::Int => json!({ "type": "integer" }),
        Kind::Uint => json!({ "type": "integer", "minimum": 0 }),
        Kind::Float => json!({ "type": "number" }),
        Kind::Text | Kind::Secret | Kind::Credential => number_or_text(),
        Kind::Url => json!({ "type": "string" }),
        Kind::Duration | Kind::Size => json!({ "type": ["string", "number"] }),
        Kind::Enum(words) => json!({ "enum": words }),
        Kind::Networks | Kind::Strings => json!({
            "anyOf": [
                { "type": "string" },
                { "type": "array", "items": { "type": "string" }, "maxItems": MAX_SOURCES }
            ]
        }),
        Kind::Uints => json!({ "type": "array", "items": { "type": "integer", "minimum": 0 }, "maxItems": 16 }),
        Kind::Floats => json!({ "type": "array", "items": { "type": "number" }, "maxItems": 16 }),
        Kind::Forward => json!({ "type": "array", "items": { "type": "object" }, "maxItems": MAX_FORWARDS }),
        Kind::Tracks => json!({ "type": "array", "items": { "type": "object" }, "maxItems": MAX_TRACKS }),
    }
}

fn default_of(spec: &KeySpec) -> Option<Value> {
    if spec.default.is_empty() {
        return None;
    }
    match spec.kind {
        Kind::Bool => match spec.default {
            "yes" | "on" | "true" => Some(Value::Bool(true)),
            "no" | "off" | "false" => Some(Value::Bool(false)),
            _ => None,
        },
        Kind::Int | Kind::Uint => spec.default.parse::<i64>().ok().map(Value::from),
        Kind::Float => spec.default.parse::<f64>().ok().map(Value::from),
        Kind::Text | Kind::Url | Kind::Duration | Kind::Size | Kind::Enum(_) => {
            Some(Value::String(spec.default.to_owned()))
        }
        _ => None,
    }
}

fn describe(spec: &KeySpec) -> String {
    let family = spec.family.name();
    match spec.deprecated {
        Deprecated::No => format!("MediaMTX's `{}` ({family} family of the path keys).", spec.name),
        Deprecated::ReplacedBy(by) => format!("Deprecated: replaced by `{by}`."),
        Deprecated::Inverted(by) => format!("Deprecated: replaced by `{by}`, with the opposite meaning."),
        Deprecated::NoEffect => "Deprecated: accepted, no effect.".to_owned(),
        Deprecated::Feature(note) => format!("Deprecated: {note}."),
    }
}

/// The schema of one path (`definitions.path`): every key of the table, no other.
pub(super) fn path() -> Value {
    let mut properties = Map::new();
    for spec in KEYS {
        let mut one = match shape(spec.kind) {
            Value::Object(map) => map,
            other => Map::from_iter([("allOf".to_owned(), json!([other]))]),
        };
        one.insert("description".into(), Value::String(describe(spec)));
        if let Some(default) = default_of(spec) {
            one.insert("default".into(), default);
        }
        if spec.deprecated != Deprecated::No {
            one.insert("deprecated".into(), Value::Bool(true));
        }
        properties.insert(spec.name.to_owned(), Value::Object(one));
    }
    json!({ "type": "object", "additionalProperties": false, "properties": properties })
}
