//! The JSON Schema (draft-07) of one key's value, from its registry row
//! (F22KY2): what each [`Kind`] allows, with the row's summary as the
//! description and its default as the schema's own.

use serde_json::{Map, Value, json};

use super::keys::{Key, Kind};

/// An address as `api.listen` takes it: `host:port`, `:port`, `[::1]:port`,
/// or empty (no plain port when a TLS or Unix listener serves instead).
pub(super) const ADDRESS_PATTERN: &str = r"^$|^(\[[0-9A-Za-z:.%]+\]|[^\s:\[\]/]*):[0-9]{1,5}(/(tcp|udp))?$";

/// An IP address or a network (`10.0.0.0/8`, `fd00::/8`).
const NETWORK_PATTERN: &str = r"^[0-9A-Fa-f:.]+(/[0-9]{1,3})?$";

/// An `http://` or `https://` address, with the query a hook's address takes
/// (`http://x/webhook?path=$MTX_PATH`); no user information.
const URL_PATTERN: &str = r"^https?://[^\s/?#@]+(/[^\s?#]*)?(\?[^\s#]*)?$";

/// A share of the memory (`12.5%`) or a size (`256MiB`, `2GiB`).
const SHARE_PATTERN: &str = r"^[0-9]+(\.[0-9]+)?%$";
const SIZE_PATTERN: &str = r"^[0-9]+ ?([KkMmGg]i?[Bb])?$";

/// The most strings a scalar-or-list key is asked to hold.
const MAX_ITEMS: u64 = 64;

fn strings() -> Value {
    json!({ "type": "string" })
}

/// A scalar the parser reads as text whatever its YAML type (`password: 1234`).
fn scalar_text() -> Value {
    json!({ "type": ["string", "number", "boolean"] })
}

fn int(min: u64, max: Option<u64>) -> Value {
    let mut out = Map::new();
    out.insert("type".into(), json!("integer"));
    out.insert("minimum".into(), json!(min));
    if let Some(max) = max {
        out.insert("maximum".into(), json!(max));
    }
    Value::Object(out)
}

fn one_or_many(item: Value, max_items: u64) -> Value {
    json!({ "anyOf": [item.clone(), { "type": "array", "items": item, "maxItems": max_items }] })
}

/// The shape of a value of `kind`, with no description or default.
pub(super) fn shape(kind: &Kind) -> Value {
    match kind {
        Kind::Bool => json!({ "type": "boolean" }),
        Kind::Text => scalar_text(),
        Kind::Int { min, max, .. } => int(*min, *max),
        Kind::Address => json!({ "type": "string", "pattern": ADDRESS_PATTERN }),
        Kind::Url => json!({ "type": "string", "pattern": URL_PATTERN }),
        Kind::Ip => {
            json!({ "anyOf": [{ "type": "string", "format": "ipv4" }, { "type": "string", "format": "ipv6" }] })
        }
        Kind::Network => json!({ "type": "string", "pattern": NETWORK_PATTERN }),
        Kind::Any => json!({}),
        Kind::Color => json!({ "type": "string", "pattern": "^#[0-9a-fA-F]{6}$" }),
        Kind::Path | Kind::Pem | Kind::Sampled { .. } => strings(),
        Kind::Enum(words) => json!({ "enum": words }),
        Kind::List(inner) => json!({ "type": "array", "items": shape(inner) }),
        Kind::OneOrMany(inner) => one_or_many(shape(inner), MAX_ITEMS),
        Kind::Ports => json!({
            "anyOf": [
                { "type": "array", "items": int(1024, Some(65535)), "minItems": 2, "maxItems": 2 },
                { "type": "string", "pattern": "^[0-9]{4,5}-[0-9]{4,5}$" }
            ]
        }),
        Kind::Memory => json!({
            "anyOf": [
                { "type": "string", "pattern": SHARE_PATTERN },
                { "type": "string", "pattern": SIZE_PATTERN },
                int(1, Some(4096))
            ]
        }),
        Kind::Origins => one_or_many(strings(), 32),
        Kind::Records => json!({ "type": "array", "items": { "type": "object" } }),
        Kind::Section => json!({ "type": "object" }),
    }
}

/// A default as the page writes it, in the value's own JSON type.
fn default_of(kind: &Kind, text: &str) -> Option<Value> {
    match kind {
        Kind::Bool => text.parse::<bool>().ok().map(Value::Bool),
        Kind::Int { .. } => text.parse::<u64>().ok().map(Value::from),
        Kind::List(inner) => {
            let inside = text.strip_prefix('[')?.strip_suffix(']')?;
            let items: Option<Vec<Value>> = inside
                .split(',')
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .map(|item| default_of(inner, item))
                .collect();
            items.map(Value::Array)
        }
        Kind::Ports => {
            let inside = text.strip_prefix('[')?.strip_suffix(']')?;
            let ports: Option<Vec<Value>> =
                inside.split(',').map(|port| port.trim().parse::<u64>().ok().map(Value::from)).collect();
            ports.map(Value::Array)
        }
        Kind::Section | Kind::Records | Kind::OneOrMany(_) | Kind::Origins => None,
        _ => Some(Value::String(text.to_owned())),
    }
}

/// The schema of a key: its shape, its summary and its default.
pub(super) fn of_key(key: &Key) -> Value {
    let mut out = match shape(&key.kind) {
        Value::Object(map) => map,
        other => Map::from_iter([("allOf".to_owned(), json!([other]))]),
    };
    out.insert("description".into(), Value::String(key.summary.to_owned()));
    if let Some(default) = key.default.and_then(|text| default_of(&key.kind, text)) {
        out.insert("default".into(), default);
    }
    Value::Object(out)
}
