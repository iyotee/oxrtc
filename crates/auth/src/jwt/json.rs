//! A JSON reader that refuses what is ambiguous.
//!
//! `serde_json` keeps the LAST of two equal keys without a word, so
//! `{"exp": 4102444800, "exp": 1}` is read as already expired by one parser and
//! as valid until 2100 by another that keeps the first: claim smuggling. Here a
//! duplicate key, at any depth, is a refusal, and so is anything after the
//! value (`{"a":1}x`).

use std::fmt;

use serde::de::{Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Number, Value};

/// Why a text was refused. Never quotes the text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JsonError {
    /// An object has the same key twice.
    DuplicateKey,
    /// Not JSON, or trailing bytes after the value, or nested too deep.
    Invalid,
}

impl fmt::Display for JsonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateKey => f.write_str("an object has a duplicate key"),
            Self::Invalid => f.write_str("not valid JSON"),
        }
    }
}

impl std::error::Error for JsonError {}

/// A JSON value read with the duplicate-key rule at every depth.
struct Strict(Value);

impl<'de> Deserialize<'de> for Strict {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Strict;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("any JSON value")
            }

            fn visit_bool<E>(self, v: bool) -> Result<Strict, E> {
                Ok(Strict(Value::Bool(v)))
            }

            fn visit_i64<E>(self, v: i64) -> Result<Strict, E> {
                Ok(Strict(Value::Number(v.into())))
            }

            fn visit_u64<E>(self, v: u64) -> Result<Strict, E> {
                Ok(Strict(Value::Number(v.into())))
            }

            fn visit_f64<E>(self, v: f64) -> Result<Strict, E> {
                Ok(Strict(Number::from_f64(v).map_or(Value::Null, Value::Number)))
            }

            fn visit_str<E>(self, v: &str) -> Result<Strict, E> {
                Ok(Strict(Value::String(v.to_owned())))
            }

            fn visit_string<E>(self, v: String) -> Result<Strict, E> {
                Ok(Strict(Value::String(v)))
            }

            fn visit_none<E>(self) -> Result<Strict, E> {
                Ok(Strict(Value::Null))
            }

            fn visit_unit<E>(self) -> Result<Strict, E> {
                Ok(Strict(Value::Null))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Strict, A::Error> {
                let mut items = Vec::new();
                while let Some(Strict(item)) = seq.next_element()? {
                    items.push(item);
                }
                Ok(Strict(Value::Array(items)))
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Strict, A::Error> {
                let mut out = Map::new();
                while let Some(key) = map.next_key::<String>()? {
                    if out.contains_key(&key) {
                        return Err(serde::de::Error::custom(DUPLICATE));
                    }
                    let Strict(value) = map.next_value()?;
                    out.insert(key, value);
                }
                Ok(Strict(Value::Object(out)))
            }
        }
        deserializer.deserialize_any(V)
    }
}

/// The text serde carries from the visitor to [`parse`], which turns it into
/// [`JsonError::DuplicateKey`].
const DUPLICATE: &str = "duplicate key";

/// Reads `bytes` as one JSON value, refusing a duplicate key at any depth and
/// any byte after the value.
pub fn parse(bytes: &[u8]) -> Result<Value, JsonError> {
    let mut reader = serde_json::Deserializer::from_slice(bytes);
    let value = Strict::deserialize(&mut reader).map_err(|error| {
        if error.to_string().starts_with(DUPLICATE) { JsonError::DuplicateKey } else { JsonError::Invalid }
    })?;
    reader.end().map_err(|_| JsonError::Invalid)?;
    Ok(value.0)
}

/// Like [`parse`], and the value must be an object.
pub fn parse_object(bytes: &[u8]) -> Result<Map<String, Value>, JsonError> {
    match parse(bytes)? {
        Value::Object(map) => Ok(map),
        _ => Err(JsonError::Invalid),
    }
}

#[cfg(test)]
#[path = "json_tests.rs"]
mod tests;
