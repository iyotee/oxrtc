//! `hooks:` (oxrtc only, F23): web hooks, the events the server sends to a
//! web address (`docs/HOOKS.md`).
//!
//! MediaMTX 1.21.3 runs a command per event (`runOnRead` and twelve others,
//! each with a few variables in its environment); go2rtc 1.9.15 has no hook
//! at all. oxrtc never runs a command, so the section is a web request: the
//! keys that say what is sent where, how often, signed with what, and the
//! per-stream `hooks.streams.<stream>.on_*` keys that read MediaMTX's hook
//! names (and its camelCase spellings) as the address of a web hook.
//!
//! This file reads the YAML into [`HooksConfig`] ([`oxrtc_hooks`]), which does
//! every check that ties keys together and every range. An error names the
//! key and never the value: an address holds a token, a header a credential.

use oxrtc_hooks::config::{BODY_WORDS, Method, OnFull, RawEndpoint, limits};
use oxrtc_hooks::section::HooksConfig;
use oxrtc_hooks::sugar;
use serde_norway::{Mapping, Value};

use super::ConfigError;
use super::yaml::{invalid, scalar, string_list};
use oxrtc_hooks::config::{ConfigError as HookError, Endpoint, READER_KINDS};

/// The longest name of an endpoint, in bytes.
pub const MAX_NAME_BYTES: usize = 64;
/// The longest `hooks.server_name`, in bytes.
pub const MAX_SERVER_NAME_BYTES: usize = 64;
/// The longest key shown in a message.
const MAX_SHOWN: usize = 64;

/// Every key of `hooks:`, in the order the documents list them.
pub const HOOKS_KEYS: [&str; 10] = [
    "server_name",
    "keepalive_seconds",
    "unwatched_seconds",
    "source_failed_after",
    "reader_kinds",
    "shutdown_flush_ms",
    "max_in_flight",
    "allow_self",
    "endpoints",
    "streams",
];

fn shown(key: &str) -> String {
    key.chars().take(MAX_SHOWN).collect()
}

fn warn(warnings: &mut Vec<String>, path: &str, key: &str) {
    warnings.push(format!("unknown key {path}{} ignored", shown(key)));
}

fn mapping<'a>(value: &'a Value, path: &str) -> Result<Option<&'a Mapping>, ConfigError> {
    match value {
        Value::Null => Ok(None),
        Value::Mapping(m) => Ok(Some(m)),
        _ => Err(invalid(path, "a map")),
    }
}

fn entries<'a>(map: Option<&'a Mapping>, path: &str, warnings: &mut Vec<String>) -> Vec<(&'a str, &'a Value)> {
    let mut out = Vec::new();
    for (key, value) in map.into_iter().flatten() {
        match key.as_str() {
            Some(k) => out.push((k, value)),
            None => warnings.push(format!("non-string key in {path} ignored")),
        }
    }
    out
}

/// A key the hooks crate refused, as the configuration's own error.
fn refused(prefix: &str, error: &HookError) -> ConfigError {
    let key = if error.key.is_empty() { prefix.to_owned() } else { format!("{prefix}.{}", error.key) };
    ConfigError::Invalid(format!("{key}: {}", error.reason))
}

/// A whole number that fits a `u32`, or `None` for an empty value. The range
/// is the hooks crate's: it names the key and the range.
fn number(value: &Value, path: &str) -> Result<Option<u32>, ConfigError> {
    let expected = || invalid(path, "a whole number");
    match value {
        Value::Null => Ok(None),
        Value::Number(n) => n.as_u64().and_then(|n| u32::try_from(n).ok()).map(Some).ok_or_else(expected),
        _ => Err(expected()),
    }
}

fn ranged(value: &Value, path: &str, range: limits::Range) -> Result<Option<u32>, ConfigError> {
    let (_, min, max) = range;
    match number(value, path)? {
        Some(n) if !(min..=max).contains(&n) => Err(invalid(path, &format!("a whole number from {min} to {max}"))),
        other => Ok(other),
    }
}

fn flag(value: &Value, path: &str) -> Result<Option<bool>, ConfigError> {
    match value {
        Value::Null => Ok(None),
        Value::Bool(b) => Ok(Some(*b)),
        _ => Err(invalid(path, "true or false")),
    }
}

fn text(value: &Value, path: &str) -> Result<Option<String>, ConfigError> {
    Ok(scalar(value, path)?.filter(|s| !s.is_empty()))
}

/// A map of names to short texts (`headers`, `headers_env`).
fn pairs(value: &Value, path: &str) -> Result<Vec<(String, String)>, ConfigError> {
    let mut out = Vec::new();
    for (key, value) in mapping(value, path)?.into_iter().flatten() {
        let name = key.as_str().ok_or_else(|| invalid(path, "a map of names to texts"))?;
        let value = scalar(value, &format!("{path}.{}", shown(name)))?.unwrap_or_default();
        out.push((name.to_owned(), value));
    }
    Ok(out)
}

fn word<'a>(value: &Value, path: &str, words: &'a [&'a str]) -> Result<Option<&'a str>, ConfigError> {
    let expected = || invalid(path, &format!("one of {}", words.join(", ")));
    match value {
        Value::Null => Ok(None),
        Value::String(s) => words.iter().find(|w| w.eq_ignore_ascii_case(s)).copied().map(Some).ok_or_else(expected),
        _ => Err(expected()),
    }
}

fn endpoint_name(name: &str) -> Result<(), ConfigError> {
    let fine = !name.is_empty()
        && name.len() <= MAX_NAME_BYTES
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if fine {
        Ok(())
    } else {
        Err(invalid(
            &format!("hooks.endpoints.{}", shown(name)),
            &format!("a name of letters, digits, - and _, at most {MAX_NAME_BYTES} bytes"),
        ))
    }
}

/// Reads `hooks.endpoints.<name>`.
fn endpoint(name: &str, value: &Value, warnings: &mut Vec<String>) -> Result<Endpoint, ConfigError> {
    endpoint_name(name)?;
    let base = format!("hooks.endpoints.{name}");
    let mut raw = RawEndpoint::default();
    for (key, value) in entries(mapping(value, &base)?, &base, warnings) {
        let path = format!("{base}.{key}");
        match key {
            "url" => raw.url = text(value, &path)?,
            "method" => {
                raw.method = word(value, &path, Method::WORDS)?.and_then(Method::parse);
            }
            "events" => raw.events = Some(string_list(value, &path)?).filter(|l| !l.is_empty()),
            "streams" => raw.streams = Some(string_list(value, &path)?).filter(|l| !l.is_empty()),
            "body" => raw.body = word(value, &path, BODY_WORDS)?.map(str::to_owned),
            "body_template" => raw.body_template = text(value, &path)?,
            "content_type" => raw.content_type = text(value, &path)?,
            "headers" => raw.headers = pairs(value, &path)?,
            "headers_env" => raw.headers_env = pairs(value, &path)?,
            "secret_env" => raw.secret_env = text(value, &path)?,
            "secret_env_next" => raw.secret_env_next = text(value, &path)?,
            "timeout_ms" => raw.timeout_ms = number(value, &path)?,
            "connect_timeout_ms" => raw.connect_timeout_ms = number(value, &path)?,
            "retries" => raw.retries = number(value, &path)?,
            "retry_max_ms" => raw.retry_max_ms = number(value, &path)?,
            "retry_window_seconds" => raw.retry_window_seconds = number(value, &path)?,
            "concurrency" => raw.concurrency = number(value, &path)?,
            "ordered" => raw.ordered = flag(value, &path)?,
            "queue" => raw.queue = number(value, &path)?,
            "on_full" => {
                raw.on_full = word(value, &path, OnFull::WORDS)?
                    .map(|w| if w == "drop_new" { OnFull::DropNew } else { OnFull::DropOldest });
            }
            "rate_per_second" => raw.rate_per_second = number(value, &path)?,
            "batch" => {
                for (key, value) in entries(mapping(value, &path)?, &path, warnings) {
                    let inner = format!("{path}.{key}");
                    match key {
                        "max" => raw.batch_max = number(value, &inner)?,
                        "wait_ms" => raw.batch_wait_ms = number(value, &inner)?,
                        other => warn(warnings, &format!("{path}."), other),
                    }
                }
            }
            "tls" => {
                for (key, value) in entries(mapping(value, &path)?, &path, warnings) {
                    let inner = format!("{path}.{key}");
                    match key {
                        "ca_file" => raw.tls_ca_file = text(value, &inner)?,
                        "pin_sha256" => raw.tls_pin_sha256 = text(value, &inner)?,
                        "insecure" => raw.tls_insecure = flag(value, &inner)?,
                        other => warn(warnings, &format!("{path}."), other),
                    }
                }
            }
            other => warn(warnings, &format!("{base}."), other),
        }
    }
    Endpoint::build(name, raw).map_err(|e| refused(&base, &e))
}

/// Reads `hooks.streams`: each stream's hooks, compiled into endpoints.
fn stream_hooks(value: &Value, warnings: &mut Vec<String>) -> Result<Vec<Endpoint>, ConfigError> {
    let mut out = Vec::new();
    for (stream, value) in entries(mapping(value, "hooks.streams")?, "hooks.streams", warnings) {
        let base = format!("hooks.streams.{}", shown(stream));
        let mut hooks = Vec::new();
        for (key, value) in entries(mapping(value, &base)?, &base, warnings) {
            if sugar::is_hook_key(key) {
                hooks.push((key.to_owned(), string_list(value, &format!("{base}.{key}"))?));
            } else {
                warn(warnings, &format!("{base}."), key);
            }
        }
        out.extend(
            sugar::compile(stream, &hooks, warnings)
                .map_err(|e| ConfigError::Invalid(format!("hooks.{}: {}", e.key, e.reason)))?,
        );
    }
    Ok(out)
}

/// Reads the whole `hooks:` section.
///
/// # Errors
/// The first key that is refused; the message names it and never its value.
pub fn parse(value: &Value, warnings: &mut Vec<String>) -> Result<HooksConfig, ConfigError> {
    let mut hooks = HooksConfig::default();
    let mut written = Vec::new();
    let mut compiled = Vec::new();
    for (key, value) in entries(mapping(value, "hooks")?, "hooks", warnings) {
        let path = format!("hooks.{key}");
        match key {
            "server_name" => {
                if let Some(name) = text(value, &path)? {
                    let fine = name.len() <= MAX_SERVER_NAME_BYTES && name.bytes().all(|b| (b' '..0x7f).contains(&b));
                    if !fine {
                        return Err(invalid(&path, &format!("printable ASCII, at most {MAX_SERVER_NAME_BYTES} bytes")));
                    }
                    hooks.server_name = name;
                }
            }
            "keepalive_seconds" => {
                let n = ranged(value, &path, limits::KEEPALIVE_SECONDS)?.unwrap_or(limits::KEEPALIVE_SECONDS.0);
                if n != 0 && n < limits::KEEPALIVE_MIN_SECONDS {
                    return Err(invalid(
                        &path,
                        &format!(
                            "0 (off), or a whole number from {} to {}",
                            limits::KEEPALIVE_MIN_SECONDS,
                            limits::KEEPALIVE_SECONDS.2
                        ),
                    ));
                }
                hooks.keepalive_seconds = n;
            }
            "unwatched_seconds" => {
                hooks.unwatched_seconds =
                    ranged(value, &path, limits::UNWATCHED_SECONDS)?.unwrap_or(limits::UNWATCHED_SECONDS.0);
            }
            "source_failed_after" => {
                hooks.source_failed_after =
                    ranged(value, &path, limits::SOURCE_FAILED_AFTER)?.unwrap_or(limits::SOURCE_FAILED_AFTER.0);
            }
            "reader_kinds" => {
                let kinds = string_list(value, &path)?;
                if kinds.iter().any(|k| !READER_KINDS.contains(&k.as_str())) {
                    return Err(invalid(&path, &format!("a list of {}", READER_KINDS.join(", "))));
                }
                hooks.reader_kinds = kinds;
            }
            "shutdown_flush_ms" => {
                hooks.shutdown_flush_ms =
                    ranged(value, &path, limits::SHUTDOWN_FLUSH_MS)?.unwrap_or(limits::SHUTDOWN_FLUSH_MS.0);
            }
            "max_in_flight" => {
                hooks.max_in_flight = ranged(value, &path, limits::MAX_IN_FLIGHT)?.unwrap_or(limits::MAX_IN_FLIGHT.0);
            }
            "allow_self" => hooks.allow_self = flag(value, &path)?.unwrap_or(false),
            "endpoints" => {
                for (name, value) in entries(mapping(value, &path)?, &path, warnings) {
                    written.push(endpoint(name, value, warnings)?);
                }
            }
            "streams" => compiled = stream_hooks(value, warnings)?,
            other => warn(warnings, "hooks.", other),
        }
    }
    written.sort_by(|a, b| a.name.cmp(&b.name));
    hooks.endpoints = written;
    hooks.endpoints.extend(compiled);
    hooks.check().map_err(|e| refused("hooks", &e))?;
    Ok(hooks)
}

#[cfg(test)]
#[path = "hooks_tests.rs"]
mod tests;
