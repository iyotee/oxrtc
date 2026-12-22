//! `app:` (oxrtc only): how the process treats its own configuration, as
//! MediaMTX's top-level `logLevel`-style keys sit beside its paths: the file
//! watcher (`watch`, `watch_poll_ms`, `watch_settle_ms`) and the least time
//! between two reloads.
//!
//! go2rtc 1.9.15 reads its file once; MediaMTX 1.21.3 reloads on any change
//! with no limit on how often.

use std::time::Duration;

use serde_norway::Value;

use super::ConfigError;
use super::yaml::{grace, invalid};

/// `app.reload_min_interval_ms` unset: one reload per second.
pub const DEFAULT_RELOAD_MIN_INTERVAL_MS: u64 = 1_000;

/// `app.watch` unset: the files are watched, as MediaMTX's are.
pub const DEFAULT_WATCH: bool = true;

/// `app.watch_poll_ms` unset: every file is looked at twice a second.
pub const DEFAULT_WATCH_POLL_MS: u64 = 500;

/// The shortest `app.watch_poll_ms`.
pub const MIN_WATCH_POLL_MS: u64 = 100;

/// The longest `app.watch_poll_ms`: a minute.
pub const MAX_WATCH_POLL_MS: u64 = 60_000;

/// `app.watch_settle_ms` unset: a changed file must stay as it is for 300 ms.
pub const DEFAULT_WATCH_SETTLE_MS: u64 = 300;

/// The longest `app.watch_settle_ms`: ten seconds.
pub const MAX_WATCH_SETTLE_MS: u64 = 10_000;

/// `app:`; `None` is the default of the key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AppSection {
    /// `app.reload_min_interval_ms`: at most one reload runs per interval,
    /// whatever asks for it (`POST /api/reload`: the rest are answered `429`).
    pub reload_min_interval_ms: Option<u64>,
    /// `app.watch`: read the file sources again when one changes.
    pub watch: Option<bool>,
    /// `app.watch_poll_ms`: how often each file's metadata is looked at.
    pub watch_poll_ms: Option<u64>,
    /// `app.watch_settle_ms`: how long a changed file must stay as it is
    /// before it is read.
    pub watch_settle_ms: Option<u64>,
    /// `app.strict` (F22LD3): a warning that names an unknown key or a
    /// variable that is not set is an error.
    pub strict: Option<bool>,
}

impl AppSection {
    /// The least time between two reloads.
    pub fn reload_min_interval(&self) -> Duration {
        Duration::from_millis(self.reload_min_interval_ms.unwrap_or(DEFAULT_RELOAD_MIN_INTERVAL_MS))
    }

    /// Whether the file sources are watched.
    pub fn watching(&self) -> bool {
        self.watch.unwrap_or(DEFAULT_WATCH)
    }

    /// Whether the warnings [`super::is_strict_warning`] knows refuse the
    /// load (off unless asked).
    pub fn strict_mode(&self) -> bool {
        self.strict.unwrap_or(false)
    }

    /// How often the watcher looks at each file.
    pub fn watch_poll(&self) -> Duration {
        Duration::from_millis(self.watch_poll_ms.unwrap_or(DEFAULT_WATCH_POLL_MS))
    }

    /// How long a changed file must stay as it is before it is read.
    pub fn watch_settle(&self) -> Duration {
        Duration::from_millis(self.watch_settle_ms.unwrap_or(DEFAULT_WATCH_SETTLE_MS))
    }
}

/// Every key of `app:`, in the order the documents list them.
pub const APP_KEYS: [&str; 5] = ["reload_min_interval_ms", "watch", "watch_poll_ms", "watch_settle_ms", "strict"];

fn boolean(value: &Value, path: &str) -> Result<Option<bool>, ConfigError> {
    match value {
        Value::Null => Ok(None),
        Value::Bool(b) => Ok(Some(*b)),
        _ => Err(invalid(path, "true or false")),
    }
}

/// A whole number of milliseconds from `min` to `max`, or `None` when empty.
fn ranged(value: &Value, path: &str, min: u64, max: u64) -> Result<Option<u64>, ConfigError> {
    match value {
        Value::Null => Ok(None),
        Value::Number(n) => n
            .as_u64()
            .filter(|ms| (min..=max).contains(ms))
            .map(Some)
            .ok_or_else(|| invalid(path, &format!("a whole number from {min} to {max}"))),
        _ => Err(invalid(path, &format!("a whole number from {min} to {max}"))),
    }
}

/// Reads `app.<key>` into `app`; whether it is one of its keys.
pub(super) fn key(app: &mut AppSection, key: &str, value: &Value, path: &str) -> Result<bool, ConfigError> {
    match key {
        "reload_min_interval_ms" => app.reload_min_interval_ms = grace(value, path)?,
        "watch" => app.watch = boolean(value, path)?,
        "watch_poll_ms" => app.watch_poll_ms = ranged(value, path, MIN_WATCH_POLL_MS, MAX_WATCH_POLL_MS)?,
        "watch_settle_ms" => app.watch_settle_ms = ranged(value, path, 0, MAX_WATCH_SETTLE_MS)?,
        "strict" => app.strict = boolean(value, path)?,
        _ => return Ok(false),
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::parse;

    #[test]
    fn an_empty_section_is_the_default_interval() {
        assert_eq!(AppSection::default().reload_min_interval(), Duration::from_millis(DEFAULT_RELOAD_MIN_INTERVAL_MS));
    }

    #[test]
    fn the_interval_is_read_from_zero_to_an_hour() {
        let (config, said) = parse("app:\n  reload_min_interval_ms: 250\n").unwrap();
        assert!(said.is_empty(), "{said:?}");
        assert_eq!(config.app.reload_min_interval(), Duration::from_millis(250));
        assert_eq!(parse("app:\n  reload_min_interval_ms: 0\n").unwrap().0.app.reload_min_interval(), Duration::ZERO);
        assert!(parse("app:\n  reload_min_interval_ms: 3600000\n").is_ok());
    }

    #[test]
    fn a_value_out_of_range_is_refused_by_its_path() {
        for yaml in [
            "app:\n  reload_min_interval_ms: 3600001\n",
            "app:\n  reload_min_interval_ms: -1\n",
            "app:\n  reload_min_interval_ms: soon\n",
        ] {
            let error = parse(yaml).unwrap_err().to_string();
            assert!(error.contains("app.reload_min_interval_ms"), "{error}");
        }
    }

    #[test]
    fn the_watcher_is_on_and_its_keys_are_read_with_their_ranges() {
        let app = AppSection::default();
        assert!(app.watching());
        assert_eq!(app.watch_poll(), Duration::from_millis(500));
        assert_eq!(app.watch_settle(), Duration::from_millis(300));
        let (config, said) = parse("app:\n  watch: false\n  watch_poll_ms: 100\n  watch_settle_ms: 0\n").unwrap();
        assert!(said.is_empty(), "{said:?}");
        assert!(!config.app.watching());
        assert_eq!(config.app.watch_poll(), Duration::from_millis(100));
        assert_eq!(config.app.watch_settle(), Duration::ZERO);
        assert!(parse("app:\n  watch_poll_ms: 60000\n  watch_settle_ms: 10000\n").is_ok());
    }

    #[test]
    fn a_watcher_value_out_of_range_is_refused_by_its_path() {
        for (yaml, key) in [
            ("app:\n  watch: sometimes\n", "app.watch"),
            ("app:\n  watch_poll_ms: 99\n", "app.watch_poll_ms"),
            ("app:\n  watch_poll_ms: 60001\n", "app.watch_poll_ms"),
            ("app:\n  watch_settle_ms: 10001\n", "app.watch_settle_ms"),
            ("app:\n  watch_settle_ms: -5\n", "app.watch_settle_ms"),
        ] {
            let error = parse(yaml).unwrap_err().to_string();
            assert!(error.contains(key), "{error}");
        }
    }

    #[test]
    fn an_unknown_key_is_warned_about() {
        let (_, said) = parse("app:\n  nope: 1\n").unwrap();
        assert_eq!(said, ["unknown key app.nope ignored"]);
    }
}
