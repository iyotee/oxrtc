//! `app:` (oxrtc only): how the process treats its own configuration, as
//! MediaMTX's top-level `logLevel`-style keys sit beside its paths. The
//! file watcher's keys (`watch`, `watch_poll_ms`, `watch_settle_ms`) join
//! `reload_min_interval_ms` here with `F22RL2`.
//!
//! go2rtc 1.9.15 reads its file once; MediaMTX 1.21.3 reloads on any change
//! with no limit on how often.

use std::time::Duration;

use serde_norway::Value;

use super::ConfigError;
use super::yaml::grace;

/// `app.reload_min_interval_ms` unset: one reload per second.
pub const DEFAULT_RELOAD_MIN_INTERVAL_MS: u64 = 1_000;

/// `app:`; `None` is the default of the key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AppSection {
    /// `app.reload_min_interval_ms`: at most one reload runs per interval,
    /// whatever asks for it (`POST /api/reload`: the rest are answered `429`).
    pub reload_min_interval_ms: Option<u64>,
}

impl AppSection {
    /// The least time between two reloads.
    pub fn reload_min_interval(&self) -> Duration {
        Duration::from_millis(self.reload_min_interval_ms.unwrap_or(DEFAULT_RELOAD_MIN_INTERVAL_MS))
    }
}

/// Every key of `app:`, in the order the documents list them.
pub const APP_KEYS: [&str; 1] = ["reload_min_interval_ms"];

/// Reads `app.<key>` into `app`; whether it is one of its keys.
pub(super) fn key(app: &mut AppSection, key: &str, value: &Value, path: &str) -> Result<bool, ConfigError> {
    match key {
        "reload_min_interval_ms" => app.reload_min_interval_ms = grace(value, path)?,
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
    fn an_unknown_key_is_warned_about() {
        let (_, said) = parse("app:\n  nope: 1\n").unwrap();
        assert_eq!(said, ["unknown key app.nope ignored"]);
    }
}
