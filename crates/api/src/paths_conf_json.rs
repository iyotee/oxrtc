//! A path's configuration as JSON: what `GET /api/paths/config` writes and
//! what `POST`, `PATCH` and `PUT` read (N-PATHS-REGEX PA2).
//!
//! The notation is MediaMTX's (`GET /v3/config/paths/get/<name>` on 1.21.3):
//! camelCase keys, durations as the strings Go's `time.Duration` prints with
//! MediaMTX's day unit (`10s`, `1h0m0s`, `2d`; zero is the empty string), sizes
//! as `bytefmt` prints them (`50M`, `1.5G`, `0B`), lists as arrays. Reading is as
//! strict as Go's `encoding/json`: a key that is not in the table is
//! `json: unknown field "x"`, a value of another JSON type is `json: cannot
//! unmarshal string into Go value of type bool` (MediaMTX's words), and then
//! the value goes through the same parser as the file's, which says what is wrong
//! with it and never quotes it (a source holds a password).
//!
//! What is shown differs from MediaMTX in one way, on purpose: a secret is not
//! written (MediaMTX 1.21.3 returns passphrases and bearer tokens as they are).
//! A passphrase, a bearer token and a credential read `<redacted>`; a URL, a
//! forward destination and a list of sources are shown as the rest of the API
//! shows them (`***` for the user information and the secret query values). A
//! `PATCH` that sends one back as it was shown keeps the old secret.

use std::borrow::Cow;

use serde_json::{Map, Number, Value as Json};
use serde_norway::Value as Yaml;

use crate::config::{ConfigError, KeySpec, Kind, PATH_KEYS, PathPartial, PathValue, REDACTED, parse_path_value};

/// The most bytes of a request body of the path routes.
pub(crate) const MAX_BODY_BYTES: usize = 64 * 1024;

const NS_PER_SECOND: u64 = 1_000_000_000;
const NS_PER_DAY: u64 = 86_400 * NS_PER_SECOND;

/// `n` with the fraction of `unit` digits after it, trailing zeros dropped
/// (Go's `fmtFrac`).
fn fraction(n: u64, unit: u64, digits: usize) -> String {
    let (whole, rest) = (n / unit, n % unit);
    if rest == 0 {
        return whole.to_string();
    }
    let text = format!("{rest:0digits$}");
    format!("{whole}.{}", text.trim_end_matches('0'))
}

/// Go's `time.Duration.String`: `0s`, `1.5s`, `100ms`, `1h0m0s`.
fn go_duration(ns: i64) -> String {
    if ns == 0 {
        return "0s".to_owned();
    }
    let sign = if ns < 0 { "-" } else { "" };
    let u = ns.unsigned_abs();
    let body = if u < 1_000 {
        format!("{u}ns")
    } else if u < 1_000_000 {
        format!("{}\u{b5}s", fraction(u, 1_000, 3))
    } else if u < NS_PER_SECOND {
        format!("{}ms", fraction(u, 1_000_000, 6))
    } else {
        let seconds = u / NS_PER_SECOND;
        let (h, m) = (seconds / 3600, seconds / 60 % 60);
        let s = fraction(seconds % 60 * NS_PER_SECOND + u % NS_PER_SECOND, NS_PER_SECOND, 9);
        if h > 0 {
            format!("{h}h{m}m{s}s")
        } else if m > 0 {
            format!("{m}m{s}s")
        } else {
            format!("{s}s")
        }
    };
    format!("{sign}{body}")
}

/// MediaMTX's duration in JSON: Go's, with whole days written `2d` and a
/// longer one `1d12h0m0s`; zero is the empty string.
pub(crate) fn duration_text(ns: i64) -> String {
    if ns == 0 {
        return String::new();
    }
    let u = ns.unsigned_abs();
    if u < NS_PER_DAY {
        return go_duration(ns);
    }
    let sign = if ns < 0 { "-" } else { "" };
    let (days, rest) = (u / NS_PER_DAY, u % NS_PER_DAY);
    if rest == 0 {
        format!("{sign}{days}d")
    } else {
        format!("{sign}{days}d{}", go_duration(i64::try_from(rest).unwrap_or(0)))
    }
}

/// MediaMTX's size in JSON (`bytefmt.ByteSize`): the largest of B, K, M, G,
/// T, P, E that fits, one decimal, `.0` dropped; zero is `0B`.
pub(crate) fn size_text(bytes: u64) -> String {
    const UNITS: [(&str, u64); 6] =
        [("E", 1 << 60), ("P", 1 << 50), ("T", 1 << 40), ("G", 1 << 30), ("M", 1 << 20), ("K", 1 << 10)];
    if bytes == 0 {
        return "0B".to_owned();
    }
    let Some((unit, scale)) = UNITS.iter().find(|(_, scale)| bytes >= *scale) else {
        return format!("{bytes}B");
    };
    // The ratio is exact enough in f64 for one decimal (a size is under 2^63).
    #[allow(clippy::cast_precision_loss)]
    let value = bytes as f64 / *scale as f64;
    let text = format!("{value:.1}");
    format!("{}{unit}", text.strip_suffix(".0").unwrap_or(&text))
}

fn shown_secret(text: &str) -> String {
    if text.is_empty() { String::new() } else { REDACTED.to_owned() }
}

fn shown_text(spec: &KeySpec, text: &str) -> String {
    match spec.kind {
        Kind::Secret | Kind::Credential => shown_secret(text),
        Kind::Url => oxrtc_core::spec::redact(text),
        _ => text.to_owned(),
    }
}

fn record_json(spec: &KeySpec, record: &[(String, PathValue)], full: &[(&str, Json)]) -> Json {
    let mut map = Map::new();
    for (name, default) in full {
        map.insert((*name).to_owned(), default.clone());
    }
    for (key, value) in record {
        let json = match value {
            PathValue::Text(text) if spec.kind == Kind::Forward && key == "dest" => {
                Json::String(oxrtc_core::spec::redact(text))
            }
            PathValue::Text(text) if key == "whipBearerToken" => Json::String(shown_secret(text)),
            PathValue::Text(text) => Json::String(text.clone()),
            PathValue::Bool(b) => Json::Bool(*b),
            PathValue::Int(i) => Json::from(*i),
            _ => Json::Null,
        };
        map.insert(key.clone(), json);
    }
    Json::Object(map)
}

/// A number as Go writes a `float64`: `1`, not `1.0`.
fn float_json(value: f64) -> Json {
    #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
    if value.fract() == 0.0 && value.abs() < 1e15 {
        return Json::from(value as i64);
    }
    Number::from_f64(value).map_or(Json::Null, Json::Number)
}

/// A value as MediaMTX writes it, secrets hidden.
pub(crate) fn value_json(spec: &KeySpec, value: &PathValue) -> Json {
    match value {
        PathValue::Bool(b) => Json::Bool(*b),
        PathValue::Int(i) => Json::from(*i),
        PathValue::Float(bits) => float_json(f64::from_bits(*bits)),
        PathValue::Text(text) => Json::String(shown_text(spec, text)),
        PathValue::Duration(ns) => Json::String(duration_text(*ns)),
        PathValue::Size(bytes) => Json::String(size_text(*bytes)),
        PathValue::Uints(items) => Json::Array(items.iter().map(|n| Json::from(*n)).collect()),
        PathValue::Floats(items) => Json::Array(items.iter().map(|b| float_json(f64::from_bits(*b))).collect()),
        PathValue::Strings(items) => Json::Array(
            items
                .iter()
                .map(|s| {
                    Json::String(if spec.kind == Kind::Networks { s.clone() } else { oxrtc_core::spec::redact(s) })
                })
                .collect(),
        ),
        PathValue::Records(records) => {
            // MediaMTX writes every field of a record, set or not.
            let full: &[(&str, Json)] = if spec.kind == Kind::Tracks {
                &[
                    ("codec", Json::Null),
                    ("sampleRate", Json::from(0)),
                    ("channelCount", Json::from(0)),
                    ("muLaw", Json::Bool(false)),
                ]
            } else {
                &[
                    ("dest", Json::Null),
                    ("destFingerprint", Json::String(String::new())),
                    ("moqTransport", Json::String(String::new())),
                    ("whipBearerToken", Json::String(String::new())),
                ]
            };
            Json::Array(records.iter().map(|record| record_json(spec, record, full)).collect())
        }
    }
}

/// The keys a path shows: MediaMTX's current ones and oxrtc's, not the
/// deprecated ones and not the legacy per-path credentials (`readUser` and
/// the like), which MediaMTX 1.21.3 does not write either.
fn shown_keys() -> impl Iterator<Item = &'static KeySpec> {
    PATH_KEYS.iter().filter(|spec| {
        matches!(spec.deprecated, crate::config::Deprecated::No) && spec.family != crate::config::Family::Auth
    })
}

/// One path's configuration, every key with its value in force: the entry's
/// own, else `defaults`', else MediaMTX's. `name` is the entry's name
/// (`""` for the defaults).
pub(crate) fn conf_json(name: &str, defaults: &PathPartial, entry: &PathPartial) -> Json {
    let mut map = Map::new();
    map.insert("name".to_owned(), Json::String(name.to_owned()));
    for spec in shown_keys() {
        let value = crate::config::path_effective(defaults, entry, spec.name);
        map.insert(spec.name.to_owned(), value_json(spec, &value));
    }
    Json::Object(map)
}

// --- reading -----------------------------------------------------------

/// What Go calls a JSON value in `cannot unmarshal <this> into Go value`.
fn go_kind(json: &Json) -> Cow<'static, str> {
    match json {
        Json::Null => Cow::Borrowed("null"),
        Json::Bool(_) => Cow::Borrowed("bool"),
        Json::Number(n) => Cow::Owned(format!("number {n}")),
        Json::String(_) => Cow::Borrowed("string"),
        Json::Array(_) => Cow::Borrowed("array"),
        Json::Object(_) => Cow::Borrowed("object"),
    }
}

/// `json: cannot unmarshal <json> into Go value of type <go>`; a number is
/// named by its value only when Go does (it did not fit the type).
fn mismatch(json: &Json, go_type: &str) -> String {
    let kind = match json {
        Json::Number(_) if go_type == "string" || go_type == "bool" => Cow::Borrowed("number"),
        other => go_kind(other),
    };
    format!("json: cannot unmarshal {kind} into Go value of type {go_type}")
}

fn number_yaml(n: &Number) -> Option<Yaml> {
    if let Some(i) = n.as_i64() {
        Some(Yaml::Number(i.into()))
    } else if let Some(u) = n.as_u64() {
        Some(Yaml::Number(u.into()))
    } else {
        n.as_f64().map(|f| Yaml::Number(f.into()))
    }
}

/// The JSON value of a key as the YAML value the file's parser reads, after
/// Go's type check for the key's kind.
fn to_yaml(kind: Kind, json: &Json) -> Result<Yaml, String> {
    let string = |json: &Json| match json {
        Json::String(s) => Ok(Yaml::String(s.clone())),
        other => Err(mismatch(other, "string")),
    };
    match kind {
        Kind::Bool => match json {
            Json::Bool(b) => Ok(Yaml::Bool(*b)),
            other => Err(mismatch(other, "bool")),
        },
        Kind::Int | Kind::Uint => match json {
            Json::Number(n) if n.is_i64() || n.is_u64() => number_yaml(n).ok_or_else(|| mismatch(json, "int")),
            other => Err(mismatch(other, if kind == Kind::Uint { "uint" } else { "int" })),
        },
        Kind::Float => match json {
            Json::Number(n) => number_yaml(n).ok_or_else(|| mismatch(json, "float64")),
            other => Err(mismatch(other, "float64")),
        },
        Kind::Uints | Kind::Floats => {
            let go_type = if kind == Kind::Uints { "[]uint" } else { "[]float64" };
            let Json::Array(items) = json else { return Err(mismatch(json, go_type)) };
            items
                .iter()
                .map(|item| match item {
                    Json::Number(n) => number_yaml(n).ok_or_else(|| mismatch(json, go_type)),
                    _ => Err(mismatch(json, go_type)),
                })
                .collect::<Result<Vec<_>, _>>()
                .map(Yaml::Sequence)
        }
        Kind::Networks => {
            let Json::Array(items) = json else { return Err(mismatch(json, "[]string")) };
            items.iter().map(string).collect::<Result<Vec<_>, _>>().map(Yaml::Sequence)
        }
        Kind::Strings => match json {
            Json::String(_) => string(json),
            Json::Array(items) => items.iter().map(string).collect::<Result<Vec<_>, _>>().map(Yaml::Sequence),
            other => Err(mismatch(other, "[]string")),
        },
        Kind::Forward | Kind::Tracks => {
            let Json::Array(items) = json else { return Err(mismatch(json, "[]conf.Record")) };
            items.iter().map(record_yaml).collect::<Result<Vec<_>, _>>().map(Yaml::Sequence)
        }
        Kind::Text | Kind::Secret | Kind::Url | Kind::Duration | Kind::Size | Kind::Enum(_) | Kind::Credential => {
            string(json)
        }
    }
}

fn record_yaml(json: &Json) -> Result<Yaml, String> {
    let Json::Object(map) = json else { return Err(mismatch(json, "conf.Record")) };
    let mut out = serde_norway::Mapping::new();
    for (key, value) in map {
        let yaml = match value {
            Json::Bool(b) => Yaml::Bool(*b),
            Json::String(s) => Yaml::String(s.clone()),
            Json::Number(n) => number_yaml(n).ok_or_else(|| mismatch(value, "uint"))?,
            other => return Err(mismatch(other, "string")),
        };
        out.insert(Yaml::String(key.clone()), yaml);
    }
    Ok(Yaml::Mapping(out))
}

/// What a value was before, when a body sends a hidden secret back as it was
/// shown: the hidden form is replaced by the secret before the value is read.
fn restore(spec: &KeySpec, json: &mut Json, old: Option<&PathValue>) {
    match (spec.kind, json, old) {
        (Kind::Secret | Kind::Credential, Json::String(text), Some(PathValue::Text(was))) if text == REDACTED => {
            text.clone_from(was);
        }
        (Kind::Url, Json::String(text), Some(PathValue::Text(was))) if *text == oxrtc_core::spec::redact(was) => {
            text.clone_from(was);
        }
        (Kind::Strings, Json::Array(items), Some(PathValue::Strings(was))) => {
            for (item, before) in items.iter_mut().zip(was) {
                if item.as_str() == Some(&oxrtc_core::spec::redact(before)) {
                    *item = Json::String(before.clone());
                }
            }
        }
        (Kind::Strings, json @ Json::String(_), Some(PathValue::Strings(was))) if was.len() == 1 => {
            if let (Some(text), Some(before)) = (json.as_str(), was.first())
                && text == oxrtc_core::spec::redact(before)
            {
                *json = Json::String(before.clone());
            }
        }
        (Kind::Forward, Json::Array(items), Some(PathValue::Records(was))) => {
            for (item, before) in items.iter_mut().zip(was) {
                restore_record(item, before);
            }
        }
        _ => {}
    }
}

fn restore_record(item: &mut Json, before: &[(String, PathValue)]) {
    let Json::Object(map) = item else { return };
    for (key, value) in before {
        let PathValue::Text(was) = value else { continue };
        let Some(Json::String(text)) = map.get_mut(key) else { continue };
        let hidden = match key.as_str() {
            "dest" => *text == oxrtc_core::spec::redact(was),
            "whipBearerToken" => text == REDACTED,
            _ => false,
        };
        if hidden {
            text.clone_from(was);
        }
    }
}

/// A request body (a JSON object of keys) as the settings it gives. `old`
/// holds what the path has now, for the secrets a patch sends back as shown.
/// An empty value (`null`) gives nothing; `name` is accepted and ignored, as
/// MediaMTX does (the name is the URL's).
pub(crate) fn read_body(body: &[u8], old: Option<&PathPartial>) -> Result<PathPartial, String> {
    if body.len() > MAX_BODY_BYTES {
        return Err(format!("the body is larger than {MAX_BODY_BYTES} bytes"));
    }
    let json: Json = match serde_json::from_slice(body) {
        Ok(json) => json,
        Err(e) if e.is_eof() => return Err("unexpected end of JSON input".to_owned()),
        Err(e) if e.is_syntax() || e.is_data() => return Err("invalid JSON".to_owned()),
        Err(_) => return Err("the body is not JSON".to_owned()),
    };
    let map = match json {
        Json::Null => return Ok(PathPartial::default()),
        Json::Object(map) => map,
        other => return Err(mismatch(&other, "map[string]jsontext.Value")),
    };
    let mut out = PathPartial::default();
    for (key, mut value) in map {
        if key == "name" {
            continue;
        }
        let Some(spec) = crate::config::path_key(&key) else {
            return Err(format!("json: unknown field \"{}\"", go_escape(&key)));
        };
        if value.is_null() {
            continue;
        }
        restore(spec, &mut value, old.and_then(|o| o.get(spec.name)));
        let yaml = to_yaml(spec.kind, &value)?;
        let parsed = parse_path_value(spec.kind, &yaml, spec.name).map_err(message)?;
        out.set(spec.name, parsed);
    }
    Ok(out)
}

/// What a [`ConfigError`] says, without the prefix of its kind.
pub(crate) fn message(error: ConfigError) -> String {
    match error {
        ConfigError::Invalid(text) => text,
        other => other.to_string(),
    }
}

/// A field name as Go's `%q` writes it, cut short: a name is the caller's.
fn go_escape(key: &str) -> String {
    key.chars().take(64).flat_map(char::escape_default).collect()
}

#[cfg(test)]
#[path = "paths_conf_json_tests.rs"]
mod tests;
