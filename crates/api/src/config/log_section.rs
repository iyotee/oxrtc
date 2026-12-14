//! `log:`: the server's level and a level for each module that has its own
//! (F22LG1).
//!
//! go2rtc 1.9.15 reads `log:` as one map: `level`, `format`, `output`,
//! `time`, and any other key is a module's name whose value is that module's
//! level (`log.hls: trace`; measured: its trace lines and no other module's
//! show). MediaMTX 1.21.3 has the one `logLevel`. oxrtc reads go2rtc's map:
//! which names are modules is `apps/oxrtc/src/logging/modules.rs`'s table
//! (the binary owns it; this crate only reads the syntax of a name), and a
//! name outside it is said when the levels are applied.

use std::collections::BTreeMap;

use serde_norway::Value;

use super::yaml::scalar;
use super::{ConfigError, DEFAULT_LOG_LEVEL};

/// Most `log.<module>` entries a file may carry.
pub const MAX_LOG_MODULES: usize = 64;
/// Longest module name (`a-z0-9_`).
pub const MAX_LOG_MODULE_BYTES: usize = 32;
/// The keys of go2rtc's `log:` map that are not a module: `level`, `format`
/// and `time` are read, `output` is not read yet (`unknown key ... ignored`,
/// as before), and none of them is ever a module's name.
pub const LOG_RESERVED_KEYS: [&str; 3] = ["format", "output", "time"];

/// `log:`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogSection {
    /// `log.level`: `trace`, `debug`, `info`, `warn`, `error`, `off`; the
    /// level of every module that has no entry of its own.
    pub level: String,
    /// `log.<module>`: a module's own level, by the module's name.
    pub modules: BTreeMap<String, String>,
    /// `log.format`: `text`, `color`, `json`, `jsonl`; empty is colour on a
    /// terminal and plain text otherwise (the names are checked where the
    /// logger applies them, with the other levels and names).
    pub format: String,
    /// `log.time`: `UNIXMS`, `UNIXMICRO`, `UNIXNANO`, `RFC3339`; `Some("")`
    /// is no time at all, `None` (the key absent) the format's own.
    pub time: Option<String>,
}

impl Default for LogSection {
    fn default() -> Self {
        Self { level: DEFAULT_LOG_LEVEL.to_owned(), modules: BTreeMap::new(), format: String::new(), time: None }
    }
}

/// Whether `name` can be a module's name: 1 to 32 of `a-z0-9_`, and not one
/// of go2rtc's own non-module keys.
fn is_module_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_LOG_MODULE_BYTES
        && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        && !LOG_RESERVED_KEYS.contains(&name)
}

/// Reads `log.<key>` into `log`; whether it is one of its keys.
pub(super) fn key(log: &mut LogSection, key: &str, value: &Value, path: &str) -> Result<bool, ConfigError> {
    match key {
        "level" => log.level = scalar(value, path)?.unwrap_or_else(|| log.level.clone()),
        "format" => log.format = scalar(value, path)?.unwrap_or_default().trim().to_owned(),
        // An empty value is a value here: go2rtc's `time: ""` shows no time.
        "time" => log.time = Some(scalar(value, path)?.unwrap_or_default().trim().to_owned()),
        name if is_module_name(name) => {
            // An empty value leaves the module on `log.level`.
            if let Some(level) = scalar(value, path)? {
                if !log.modules.contains_key(name) && log.modules.len() >= MAX_LOG_MODULES {
                    return Err(ConfigError::Invalid(format!("log: more than {MAX_LOG_MODULES} modules")));
                }
                log.modules.insert(name.to_owned(), level);
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}
