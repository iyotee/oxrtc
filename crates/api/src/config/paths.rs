//! `paths:` and `pathDefaults:` (MediaMTX's notation, read as MediaMTX reads it).
//!
//! A path is a name (`cam1`, `live/cam1`) or a pattern (`~^cam(\d+)$`) that
//! holds the settings of one stream; `pathDefaults:` gives every path its
//! defaults. This module reads the text into [`PathsSection`]: every key of
//! the table in [`super::paths_keys`], typed, with the unknown key refused
//! (naming the closest one), a key given twice refused (by the YAML reader),
//! the deprecated keys accepted with MediaMTX's warnings, and no value ever
//! quoted in an error or a `Debug`. The cross-key rules MediaMTX applies when
//! it validates a path are [`super::paths_rules`].
//!
//! Which entry serves a name, the regular expressions and the substitution of
//! `$G1` are the core's (`oxrtc_core::paths`); this is only the file.

use std::fmt;

use serde_norway::{Mapping, Value};

use super::ConfigError;
use super::paths_keys::{self, Deprecated, KeySpec, Kind};
use super::paths_value::{PathValue, parse_value};

/// The most entries `paths:` holds.
pub const MAX_PATH_ENTRIES: usize = 1024;
/// The longest name or pattern of an entry, in bytes (a client-created name's bound).
pub const MAX_PATH_NAME_BYTES: usize = 1024;

/// The settings one entry (or `pathDefaults:`) gives, in file order: only the
/// keys the file writes. A key left empty (`record:`) is not given.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct PathPartial {
    values: Vec<(&'static str, PathValue)>,
}

impl PathPartial {
    /// The value the file gives `key`, or `None`.
    pub fn get(&self, key: &str) -> Option<&PathValue> {
        self.values.iter().find(|(k, _)| *k == key).map(|(_, v)| v)
    }

    /// The keys given and their values, in file order.
    pub fn iter(&self) -> impl Iterator<Item = (&'static str, &PathValue)> {
        self.values.iter().map(|(k, v)| (*k, v))
    }

    /// How many keys are given.
    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// Whether no key is given (an entry that is all defaults).
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// Gives `key` the value `value` (a key given already keeps its place).
    /// `key` is the table's own spelling: a name that is not in the table is
    /// not written (the path API reads its keys through the table first).
    pub fn set(&mut self, key: &str, value: PathValue) {
        let Some(spec) = paths_keys::spec(key) else { return };
        match self.values.iter_mut().find(|(k, _)| *k == spec.name) {
            Some(slot) => slot.1 = value,
            None => self.values.push((spec.name, value)),
        }
    }

    /// Gives every key `other` gives its value there (a patch).
    pub fn merge(&mut self, other: &Self) {
        for (key, value) in other.iter() {
            self.set(key, value.clone());
        }
    }
}

/// `paths:` and `pathDefaults:` together.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct PathsSection {
    /// `pathDefaults:`.
    pub defaults: PathPartial,
    /// `paths:`: the name or pattern as written (`~` kept) and its settings.
    pub entries: Vec<(String, PathPartial)>,
}

/// The value of a key with nothing given: MediaMTX's own default.
pub fn builtin(spec: &KeySpec) -> PathValue {
    let default = spec.default;
    let value = match spec.kind {
        Kind::Int
        | Kind::Uint
        | Kind::Float
        | Kind::Uints
        | Kind::Floats
        | Kind::Networks
        | Kind::Strings
        | Kind::Forward
        | Kind::Tracks => serde_norway::from_str::<Value>(default).unwrap_or(Value::Null),
        _ => Value::String(default.to_owned()),
    };
    // A table that does not parse is a bug the unit test of the table finds.
    parse_value(spec.kind, &value, spec.name).unwrap_or(PathValue::Text(String::new()))
}

/// How a secret is shown: never.
const SHOWN_SECRET: &str = "<redacted>";

fn shown_value(spec: &KeySpec, value: &PathValue) -> String {
    match (spec.kind, value) {
        (Kind::Secret | Kind::Credential, _) => SHOWN_SECRET.to_owned(),
        (Kind::Url, PathValue::Text(s)) => oxrtc_core::spec::redact(s),
        (Kind::Forward, PathValue::Records(items)) => format!("[{} destinations, credentials redacted]", items.len()),
        (Kind::Strings, PathValue::Strings(items)) => {
            let shown: Vec<String> = items.iter().map(|s| oxrtc_core::spec::redact(s)).collect();
            format!("{shown:?}")
        }
        (_, PathValue::Text(s)) => format!("{s:?}"),
        (_, other) => format!("{other:?}"),
    }
}

impl fmt::Debug for PathValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bool(b) => write!(f, "{b}"),
            Self::Int(i) => write!(f, "{i}"),
            Self::Float(bits) => write!(f, "{}", f64::from_bits(*bits)),
            // Never the text: a PathValue does not know whether its key holds a secret.
            Self::Text(s) => write!(f, "<text of {} bytes>", s.len()),
            Self::Duration(ns) => write!(f, "{ns}ns"),
            Self::Size(bytes) => write!(f, "{bytes}B"),
            Self::Uints(v) => write!(f, "{v:?}"),
            Self::Floats(v) => write!(f, "{:?}", v.iter().map(|b| f64::from_bits(*b)).collect::<Vec<_>>()),
            Self::Strings(v) => write!(f, "{v:?}"),
            Self::Records(v) => write!(f, "[{} records]", v.len()),
        }
    }
}

impl fmt::Debug for PathPartial {
    /// Secrets and the credentials of a source never appear.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut map = f.debug_map();
        for (key, value) in &self.values {
            let shown = paths_keys::spec(key).map_or_else(|| SHOWN_SECRET.to_owned(), |s| shown_value(s, value));
            map.entry(key, &format_args!("{shown}"));
        }
        map.finish()
    }
}

impl fmt::Debug for PathsSection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PathsSection").field("defaults", &self.defaults).field("entries", &self.entries).finish()
    }
}

fn invalid(message: String) -> ConfigError {
    ConfigError::Invalid(message)
}

fn shown_name(name: &str) -> String {
    name.chars().take(64).collect()
}

/// MediaMTX's deprecation warning for a key given in `path` (`paths.cam1`).
fn deprecation(spec: &KeySpec, path: &str) -> Option<String> {
    Some(match spec.deprecated {
        Deprecated::No => return None,
        Deprecated::ReplacedBy(new) => {
            format!("{path}.{}: parameter '{}' is deprecated and has been replaced with '{new}'", spec.name, spec.name)
        }
        Deprecated::Inverted(new) => {
            format!("{path}.{}: parameter '{}' is deprecated and has been replaced with '{new}'", spec.name, spec.name)
        }
        Deprecated::NoEffect => {
            format!("{path}.{}: parameter '{}' is deprecated and has no effect", spec.name, spec.name)
        }
        Deprecated::Feature(text) => format!("{path}.{}: {text}", spec.name),
    })
}

/// The settings of one entry (`path` is `paths.cam1` or `pathDefaults`):
/// `null` is an entry of defaults only.
pub fn partial(value: &Value, path: &str, warnings: &mut Vec<String>) -> Result<PathPartial, ConfigError> {
    let map: Option<&Mapping> = match value {
        Value::Null => None,
        Value::Mapping(m) => Some(m),
        _ => return Err(invalid(format!("{path}: expected a map of settings"))),
    };
    let mut out = PathPartial::default();
    for (key, value) in map.into_iter().flatten() {
        let Some(name) = key.as_str() else {
            return Err(invalid(format!("{path}: a key that is not a string")));
        };
        let Some(spec) = paths_keys::spec(name) else {
            let hint = paths_keys::closest(name).map(|c| format!(" - did you mean '{c}'?")).unwrap_or_default();
            return Err(invalid(format!("unknown key '{}' in {path}{hint}", shown_name(name))));
        };
        if value.is_null() {
            continue;
        }
        let parsed = parse_value(spec.kind, value, &format!("{path}.{name}"))?;
        if let Some(text) = deprecation(spec, path) {
            warnings.push(text);
        }
        out.values.push((spec.name, parsed));
    }
    Ok(out)
}

/// What a `paths:` key is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameKind {
    /// `all`, `all_others`, `~^.*$`: the entry for every other name.
    AllOthers,
    /// `~...`: a regular expression (compiled by the core's table).
    Pattern,
    /// A name.
    Plain,
}

/// The kind of an entry's key.
pub fn name_kind(name: &str) -> NameKind {
    match name {
        "all" | "all_others" | "~^.*$" => NameKind::AllOthers,
        _ if name.starts_with('~') => NameKind::Pattern,
        _ => NameKind::Plain,
    }
}

/// MediaMTX's `IsValidPathName`: the same rule and the same words.
pub fn check_path_name(name: &str) -> Result<(), &'static str> {
    if name.is_empty() {
        return Err("cannot be empty");
    }
    if name.starts_with('/') {
        return Err("can't begin with a slash");
    }
    if name.ends_with('/') {
        return Err("can't end with a slash");
    }
    if !name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'/' | b'.')) {
        return Err("can contain only alphanumeric characters, underscore, dot, minus, slash");
    }
    if name.split('/').any(|segment| segment == "." || segment == "..") {
        return Err("can't contain dot path segments");
    }
    Ok(())
}

/// The name of an entry's key: a string, or a number (`paths: 1:` is the
/// name `1`).
fn entry_name(key: &Value) -> Result<String, ConfigError> {
    match key {
        Value::String(s) => Ok(s.clone()),
        Value::Number(n) => Ok(n.to_string()),
        _ => Err(invalid("paths: a name that is not a string".into())),
    }
}

/// `paths:`.
pub fn entries(value: &Value, warnings: &mut Vec<String>) -> Result<Vec<(String, PathPartial)>, ConfigError> {
    let map = match value {
        Value::Null => return Ok(Vec::new()),
        Value::Mapping(m) => m,
        _ => return Err(invalid("paths: expected a map of path names".into())),
    };
    if map.len() > MAX_PATH_ENTRIES {
        return Err(invalid(format!("paths: at most {MAX_PATH_ENTRIES} entries")));
    }
    let mut out: Vec<(String, PathPartial)> = Vec::new();
    let mut all_others = false;
    for (key, value) in map {
        let name = entry_name(key)?;
        if name.len() > MAX_PATH_NAME_BYTES {
            return Err(invalid(format!("paths: a name or pattern of at most {MAX_PATH_NAME_BYTES} bytes")));
        }
        match name_kind(&name) {
            NameKind::AllOthers => {
                if std::mem::replace(&mut all_others, true) {
                    return Err(invalid("all_others, all and '~^.*$' are aliases".into()));
                }
            }
            NameKind::Pattern => {
                if name.len() == 1 {
                    return Err(invalid("invalid regular expression: the pattern is empty".into()));
                }
            }
            NameKind::Plain => {
                if let Err(rule) = check_path_name(&name) {
                    return Err(invalid(format!("invalid path name '{}': {rule}", shown_name(&name))));
                }
            }
        }
        if out.iter().any(|(existing, _)| *existing == name) {
            return Err(invalid(format!("paths: the name '{}' twice", shown_name(&name))));
        }
        let settings = partial(value, &format!("paths.{}", shown_name(&name)), warnings)?;
        out.push((name, settings));
    }
    Ok(out)
}

/// Whether a key is set to a non-empty value in an entry's own settings or
/// in the defaults (the entry wins), as MediaMTX's `newPath` merges them.
pub fn merged<'a>(defaults: &'a PathPartial, entry: &'a PathPartial, key: &str) -> Option<&'a PathValue> {
    entry.get(key).or_else(|| defaults.get(key))
}

/// A key's value after the merge, falling back to MediaMTX's default.
pub fn effective(defaults: &PathPartial, entry: &PathPartial, key: &str) -> PathValue {
    merged(defaults, entry, key)
        .cloned()
        .or_else(|| paths_keys::spec(key).map(builtin))
        .unwrap_or(PathValue::Text(String::new()))
}

#[cfg(test)]
#[path = "paths_tests.rs"]
mod tests;
