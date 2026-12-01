//! `api.origin` and `api.frame_ancestors` (D59): a single value or a list
//! of origins, each checked when the file is read (`crate::origins`).
//!
//! An error names the key and the entry's place, never its value.

use serde_norway::Value;

use super::ConfigError;
use crate::origins::{Framing, OriginPolicy};

fn invalid(path: &str, why: &str) -> ConfigError {
    ConfigError::Invalid(format!("{path}: expected {why}"))
}

/// The entries of a list, or a single value as a list of one; `None` for an
/// empty value.
fn entries<'a>(value: &'a Value, path: &str) -> Result<Option<Vec<&'a str>>, ConfigError> {
    match value {
        Value::Null => Ok(None),
        Value::String(one) => Ok(Some(vec![one.as_str()])),
        Value::Sequence(items) => items
            .iter()
            .enumerate()
            .map(|(at, item)| item.as_str().ok_or_else(|| invalid(&format!("{path}[{at}]"), "a string")))
            .collect::<Result<Vec<_>, _>>()
            .map(Some),
        _ => Err(invalid(path, "an origin or a list of origins")),
    }
}

fn at(path: &str) -> impl Fn((usize, &'static str)) -> ConfigError + '_ {
    move |(at, why)| invalid(&format!("{path}[{at}]"), why)
}

/// `api.origin`: empty, `*`, an origin, a list of origins (`*` among
/// them), or go2rtc's other values (a page of exactly the request's `Host`).
pub(super) fn origin(value: &Value, path: &str) -> Result<OriginPolicy, ConfigError> {
    match value {
        Value::Null => Ok(OriginPolicy::SameHost),
        Value::String(one) => OriginPolicy::from_scalar(one).map_err(|why| invalid(path, why)),
        // go2rtc reads any scalar as its text.
        Value::Bool(_) | Value::Number(_) => Ok(OriginPolicy::SameHostAndPort),
        _ => match entries(value, path)? {
            Some(listed) => OriginPolicy::from_list(listed).map_err(at(path)),
            None => Ok(OriginPolicy::SameHost),
        },
    }
}

/// `api.frame_ancestors`: empty (this server's own pages), `*`, an origin or
/// a list of origins.
pub(super) fn frame_ancestors(value: &Value, path: &str) -> Result<Framing, ConfigError> {
    match entries(value, path)? {
        Some(listed) if listed.iter().all(|e| e.trim().is_empty()) && listed.len() == 1 => Ok(Framing::SelfOnly),
        Some(listed) => Framing::from_list(listed).map_err(at(path)),
        None => Ok(Framing::SelfOnly),
    }
}
