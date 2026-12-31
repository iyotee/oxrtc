//! `hooks.streams.<stream>.<hook>`: MediaMTX's per-path hooks as a web
//! request, compiled into endpoints of their own.
//!
//! MediaMTX (1.21.3) runs a command per hook (`runOnRead: curl ...`); oxrtc
//! never runs one (no shell). A value here is either an address, in which
//! MediaMTX's variables (`$MTX_PATH`...) work and to which the signed
//! envelope is POSTed as JSON, or MediaMTX's own `curl` or `wget` line, sent
//! as the request that line describes ([`crate::translate`]). Every other
//! command is refused with a message that says what to write instead. The hooks that start or stop a
//! source on demand (`runOnDemand`, `runOnUnDemand`) are gate hooks, a
//! different mechanism (`docs/HOOKS.md`, "Gate hooks"), and are refused here
//! rather than taken for a notification.

use crate::config::{ConfigError, Endpoint, MAX_URLS_PER_HOOK, RawEndpoint};
use crate::mediamtx::{self, HookRow, Scope};
use crate::translate::{Translated, translate_command};

/// oxrtc's spelling of each MediaMTX hook, and MediaMTX's deprecated names.
const SNAKE: &[(&str, &str)] = &[
    ("on_init", "runOnInit"),
    ("on_demand", "runOnDemand"),
    ("on_undemand", "runOnUnDemand"),
    ("on_available", "runOnAvailable"),
    ("on_ready", "runOnReady"),
    ("on_unavailable", "runOnUnavailable"),
    ("on_not_ready", "runOnNotReady"),
    ("on_online", "runOnOnline"),
    ("on_offline", "runOnOffline"),
    ("on_read", "runOnRead"),
    ("on_unread", "runOnUnread"),
    ("on_connect", "runOnConnect"),
    ("on_disconnect", "runOnDisconnect"),
    ("on_record_segment_create", "runOnRecordSegmentCreate"),
    ("on_record_segment_complete", "runOnRecordSegmentComplete"),
];

/// Every key `hooks.streams.<stream>` takes: the snake_case names and the
/// MediaMTX camelCase spellings of the same hooks.
#[must_use]
pub fn is_hook_key(key: &str) -> bool {
    SNAKE.iter().any(|(snake, camel)| *snake == key || *camel == key)
}

/// The snake_case keys of `hooks.streams.<stream>` that compile into a
/// notification: every hook but the server-wide ones and the two gates. What
/// the registry and the page list (`docs/CONFIGURATION.md`).
#[must_use]
pub fn notification_keys() -> Vec<&'static str> {
    SNAKE
        .iter()
        .filter(|(_, camel)| {
            mediamtx::by_hook(camel)
                .is_some_and(|row| row.scope != Scope::Global && !matches!(row.hook, "runOnDemand" | "runOnUnDemand"))
        })
        .map(|(snake, _)| *snake)
        .collect()
}

/// The hook a key names, in either spelling.
pub(crate) fn row_of(key: &str) -> Option<&'static HookRow> {
    let camel = SNAKE.iter().find(|(snake, _)| *snake == key).map_or(key, |(_, camel)| *camel);
    mediamtx::by_hook(camel)
}

fn is_address(value: &str) -> bool {
    let lower = value.get(..8).unwrap_or(value).to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

/// Compiles the hooks of one `hooks.streams.<stream>` entry. `hooks` is each
/// key as written and its values (an address, or a list of them).
///
/// # Errors
/// A hook that is a command, a gate, a server-wide hook or named twice, and an
/// address a [`Endpoint`] refuses; the error names the key and never the value.
pub fn compile(
    stream: &str,
    hooks: &[(String, Vec<String>)],
    warnings: &mut Vec<String>,
) -> Result<Vec<Endpoint>, ConfigError> {
    let mut seen: Vec<&'static str> = Vec::new();
    let mut out = Vec::new();
    for (key, values) in hooks {
        let at = format!("streams.{stream}.{key}");
        let err = |reason: String| ConfigError::new(at.clone(), reason);
        let row = row_of(key).ok_or_else(|| err("not a hook (docs/HOOKS.md lists them)".into()))?;
        if values.is_empty() {
            continue;
        }
        if seen.contains(&row.hook) {
            return Err(err("the same hook is written twice (snake_case and camelCase spellings are one key)".into()));
        }
        seen.push(row.hook);
        if row.scope == Scope::Global {
            return Err(err(format!(
                "{} is server-wide: write an endpoint with events: [{}] under hooks.endpoints",
                row.hook,
                row.kind.name()
            )));
        }
        if matches!(row.hook, "runOnDemand" | "runOnUnDemand") {
            return Err(err(format!(
                "{} starts and stops a source (a gate hook), which a notification cannot do; to be told \
                 of the demand write an endpoint with events: [{}] under hooks.endpoints",
                row.hook,
                row.kind.name()
            )));
        }
        if values.len() > MAX_URLS_PER_HOOK {
            return Err(err(format!("at most {MAX_URLS_PER_HOOK} addresses")));
        }
        for (index, value) in values.iter().enumerate() {
            let raw = if is_address(value) {
                RawEndpoint { url: Some(value.clone()), ..RawEndpoint::default() }
            } else {
                match translate_command(row.hook, value) {
                    Translated::Hook(rule) => {
                        warnings.extend(rule.notes.iter().map(|note| format!("hooks.{at}: {note}")));
                        rule.endpoint
                    }
                    Translated::Unsupported(reason) => return Err(err(reason)),
                    // An empty value is a hook that is not set.
                    Translated::Dropped(_) | Translated::Setting(_) => continue,
                }
            };
            let name = if values.len() == 1 {
                format!("{stream}.{}", row.hook)
            } else {
                format!("{stream}.{}#{}", row.hook, index + 1)
            };
            let raw = RawEndpoint {
                events: Some(vec![row.kind.name().to_owned()]),
                streams: Some(vec![stream.to_owned()]),
                ..raw
            };
            let mut endpoint = Endpoint::build(&name, raw)
                .map_err(|e| ConfigError::new(at.clone(), format!("{}: {}", e.key, e.reason)))?;
            endpoint.sugar = true;
            out.push(endpoint);
        }
    }
    Ok(out)
}

#[cfg(test)]
#[path = "sugar_tests.rs"]
mod tests;
