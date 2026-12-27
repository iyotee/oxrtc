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

use super::yaml::{invalid, scalar, string_list};
use super::{ConfigError, DEFAULT_LOG_LEVEL};

/// Most `log.<module>` entries a file may carry.
pub const MAX_LOG_MODULES: usize = 64;
/// Longest module name (`a-z0-9_`).
pub const MAX_LOG_MODULE_BYTES: usize = 32;
/// Most `log.destinations` entries.
pub const MAX_LOG_DESTINATIONS: usize = 16;
/// Most rotated files `log.file_keep` may keep (`oxrtc_logsink::rotation::MAX_KEEP`).
pub const MAX_LOG_FILE_KEEP: u32 = 100;
/// Largest `log.file_max_mib`: 4 GiB.
pub const MAX_LOG_FILE_MIB: u64 = 4096;
/// Default `log.file_keep`.
pub const DEFAULT_LOG_FILE_KEEP: u32 = 7;
/// The keys of the `log:` map that are not a module (go2rtc's `format`,
/// `output` and `time`, and the file and destination keys): none of them is
/// ever a module's name.
pub const LOG_RESERVED_KEYS: [&str; 7] =
    ["format", "output", "time", "destinations", "file", "file_max_mib", "file_keep"];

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
    /// `log.output` (go2rtc's): `stdout`, `stderr`, `file`, `file:<path>`;
    /// empty is no sink (the ring only); `None` (absent) is standard output
    /// unless `log.destinations` is given.
    pub output: Option<String>,
    /// `log.destinations` (MediaMTX's): a list of `stdout`, `stderr`, `file`.
    /// `None` (absent) leaves `log.output` to decide; an empty list is no
    /// sink. Given with `log.output`, both are written to.
    pub destinations: Option<Vec<String>>,
    /// `log.file`: the path the `file` destination writes to; `None` is
    /// `oxrtc.log` in the working directory (the references' default too).
    pub file: Option<String>,
    /// `log.file_max_mib`: the size at which the file is rotated; 0 never.
    pub file_max_mib: u64,
    /// `log.file_keep`: the rotated files kept (`oxrtc.log.1` ...).
    pub file_keep: u32,
}

impl Default for LogSection {
    fn default() -> Self {
        Self {
            level: DEFAULT_LOG_LEVEL.to_owned(),
            modules: BTreeMap::new(),
            format: String::new(),
            time: None,
            output: None,
            destinations: None,
            file: None,
            file_max_mib: 0,
            file_keep: DEFAULT_LOG_FILE_KEEP,
        }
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
        "output" => log.output = Some(scalar(value, path)?.unwrap_or_default().trim().to_owned()),
        "destinations" => {
            log.destinations = match value {
                Value::Null => None,
                other => {
                    let list = string_list(other, path)?;
                    if list.len() > MAX_LOG_DESTINATIONS {
                        return Err(ConfigError::Invalid(format!("{path}: more than {MAX_LOG_DESTINATIONS} entries")));
                    }
                    Some(list.into_iter().map(|d| d.trim().to_owned()).collect())
                }
            }
        }
        "file" => log.file = scalar(value, path)?.map(|f| f.trim().to_owned()).filter(|f| !f.is_empty()),
        "file_max_mib" => log.file_max_mib = whole(value, path, MAX_LOG_FILE_MIB)?.unwrap_or(0),
        "file_keep" => {
            let keep = whole(value, path, u64::from(MAX_LOG_FILE_KEEP))?;
            log.file_keep = keep.and_then(|k| u32::try_from(k).ok()).unwrap_or(DEFAULT_LOG_FILE_KEEP);
        }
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

/// A whole number from 0 to `max`, or `None` for an empty value.
fn whole(value: &Value, path: &str, max: u64) -> Result<Option<u64>, ConfigError> {
    match value {
        Value::Null => Ok(None),
        Value::Number(n) => match n.as_u64() {
            Some(n) if n <= max => Ok(Some(n)),
            _ => Err(invalid(path, &format!("a whole number from 0 to {max}"))),
        },
        _ => Err(invalid(path, &format!("a whole number from 0 to {max}"))),
    }
}
