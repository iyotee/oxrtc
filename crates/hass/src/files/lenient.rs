//! Deserializers for the fields of Home Assistant's files: a field of the wrong
//! type is no value, it does not cost the whole record.

use serde::Deserialize;
use serde_json::{Map, Value};

/// A title that is not text is no title; `null` and numbers must not drop the
/// whole entry.
pub(super) fn lenient_string<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::String(text) => text,
        _ => String::new(),
    })
}

pub(super) fn lenient_opt_string<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::String(text) if !text.is_empty() => Some(text),
        _ => None,
    })
}

pub(super) fn lenient_map<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Map<String, Value>, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Object(map) => map,
        _ => Map::new(),
    })
}
