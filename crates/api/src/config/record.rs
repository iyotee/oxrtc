//! `record:` (oxrtc only, F19): which streams are recorded and how. The
//! per-stream and section-wide keys read into [`RecordSettings`] and
//! [`RecordOverrides`] (`oxrtc-record`); `record.streams`, the map that
//! chooses the streams, is walked in `yaml.rs` (it needs the walker's own
//! entry iteration, as `streams:` and `webrtc.ice_servers` do).
//!
//! go2rtc 1.9.15 has no recorder; MediaMTX 1.21.3 keeps the same keys on each
//! path (`record`, `recordPath`, `recordFormat`, `recordPartDuration`,
//! `recordMaxPartSize`, `recordSegmentDuration`, `recordDeleteAfter`).

use std::time::Duration;

use oxrtc_record::{
    Format, Fsync, MAX_DELETE_AFTER_SECONDS, MAX_MAX_STREAMS, MAX_MIN_FREE_MIB, MAX_PART_MIB, MAX_PATH_BYTES,
    MAX_STORE_MIB, PART_RANGE_MS, RecordOverrides, RecordSection, RecordSettings, SEGMENT_RANGE_SECONDS,
};
use serde_norway::Value;

use super::ConfigError;
use super::yaml::optional;

const MIB: u64 = 1024 * 1024;

fn invalid(path: &str, expected: &str) -> ConfigError {
    ConfigError::Invalid(format!("{path}: expected {expected}"))
}

/// A whole number from `min` to `max`, or `None` for an empty value (no
/// change: the field it feeds keeps what it already held).
fn ranged(value: &Value, path: &str, min: u64, max: u64) -> Result<Option<u64>, ConfigError> {
    let expected = || invalid(path, &format!("a whole number from {min} to {max}"));
    match value {
        Value::Null => Ok(None),
        Value::Number(n) => n.as_u64().filter(|v| (min..=max).contains(v)).map(Some).ok_or_else(expected),
        _ => Err(expected()),
    }
}

fn format_value(value: &Value, path: &str) -> Result<Option<Format>, ConfigError> {
    match value {
        Value::Null => Ok(None),
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "fmp4" => Ok(Some(Format::Fmp4)),
            "mpegts" => Ok(Some(Format::MpegTs)),
            _ => Err(invalid(path, "fmp4 or mpegts")),
        },
        _ => Err(invalid(path, "fmp4 or mpegts")),
    }
}

fn fsync_value(value: &Value, path: &str) -> Result<Option<Fsync>, ConfigError> {
    match value {
        Value::Null => Ok(None),
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "none" => Ok(Some(Fsync::None)),
            "part" => Ok(Some(Fsync::Part)),
            "segment" => Ok(Some(Fsync::Segment)),
            _ => Err(invalid(path, "none, part or segment")),
        },
        _ => Err(invalid(path, "none, part or segment")),
    }
}

/// A path template: a non-empty string of at most [`MAX_PATH_BYTES`].
fn path_value(value: &Value, path: &str) -> Result<Option<String>, ConfigError> {
    let Some(text) = optional(value, path)? else { return Ok(None) };
    if text.len() > MAX_PATH_BYTES {
        return Err(invalid(path, &format!("at most {MAX_PATH_BYTES} bytes")));
    }
    Ok(Some(text))
}

/// `record.want` / a stream's own: go2rtc's track-filter query, checked the
/// way a recorder itself would read it, so a bad filter is said at load, not
/// when the stream is first recorded.
fn want_value(value: &Value, path: &str) -> Result<Option<String>, ConfigError> {
    let Some(text) = optional(value, path)? else { return Ok(None) };
    oxrtc_core::Want::from_query(&text).map_err(|e| ConfigError::Invalid(format!("{path}: {e}")))?;
    Ok(Some(text))
}

/// Reads `record.<key>` (every key but `enabled` and `streams`, kept by
/// `yaml.rs` itself) into `settings`; whether it is one of its keys.
pub(super) fn key(settings: &mut RecordSettings, key: &str, value: &Value, path: &str) -> Result<bool, ConfigError> {
    match key {
        "format" => {
            if let Some(v) = format_value(value, path)? {
                settings.format = v;
            }
        }
        "path" => {
            if let Some(v) = path_value(value, path)? {
                settings.path = v;
            }
        }
        "part_ms" => {
            if let Some(ms) = ranged(value, path, PART_RANGE_MS.0, PART_RANGE_MS.1)? {
                settings.part = Duration::from_millis(ms);
            }
        }
        "max_part_mib" => {
            if let Some(mib) = ranged(value, path, 1, u64::try_from(MAX_PART_MIB).unwrap_or(u64::MAX))? {
                settings.max_part_bytes = usize::try_from(mib * MIB).unwrap_or(usize::MAX);
            }
        }
        "segment_seconds" => {
            if let Some(s) = ranged(value, path, SEGMENT_RANGE_SECONDS.0, SEGMENT_RANGE_SECONDS.1)? {
                settings.segment = Duration::from_secs(s);
            }
        }
        "delete_after_seconds" => {
            if let Some(s) = ranged(value, path, 0, MAX_DELETE_AFTER_SECONDS)? {
                settings.delete_after = Duration::from_secs(s);
            }
        }
        "max_stream_mib" => {
            if let Some(mib) = ranged(value, path, 0, MAX_STORE_MIB)? {
                settings.max_stream_bytes = mib * MIB;
            }
        }
        "fsync" => {
            if let Some(v) = fsync_value(value, path)? {
                settings.fsync = v;
            }
        }
        "want" => {
            if let Some(v) = want_value(value, path)? {
                settings.want = v;
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

/// Reads one entry's override of `key` into `overrides`; whether it is one of
/// its keys. The same keys as [`key`], each kept only when this entry says it.
pub(super) fn override_key(
    overrides: &mut RecordOverrides,
    key: &str,
    value: &Value,
    path: &str,
) -> Result<bool, ConfigError> {
    match key {
        "format" => overrides.format = format_value(value, path)?,
        "path" => overrides.path = path_value(value, path)?,
        "part_ms" => overrides.part = ranged(value, path, PART_RANGE_MS.0, PART_RANGE_MS.1)?.map(Duration::from_millis),
        "max_part_mib" => {
            overrides.max_part_bytes = ranged(value, path, 1, u64::try_from(MAX_PART_MIB).unwrap_or(u64::MAX))?
                .map(|mib| usize::try_from(mib * MIB).unwrap_or(usize::MAX));
        }
        "segment_seconds" => {
            overrides.segment =
                ranged(value, path, SEGMENT_RANGE_SECONDS.0, SEGMENT_RANGE_SECONDS.1)?.map(Duration::from_secs);
        }
        "delete_after_seconds" => {
            overrides.delete_after = ranged(value, path, 0, MAX_DELETE_AFTER_SECONDS)?.map(Duration::from_secs);
        }
        "max_stream_mib" => overrides.max_stream_bytes = ranged(value, path, 0, MAX_STORE_MIB)?.map(|mib| mib * MIB),
        "fsync" => overrides.fsync = fsync_value(value, path)?,
        "want" => overrides.want = want_value(value, path)?,
        _ => return Ok(false),
    }
    Ok(true)
}

/// Reads the keys of `record:` that are neither `streams` (the walker's own)
/// nor one of [`key`]'s: `enabled`, and the store-wide bounds.
pub(super) fn section_key(
    section: &mut RecordSection,
    name: &str,
    value: &Value,
    path: &str,
) -> Result<bool, ConfigError> {
    match name {
        "enabled" => {
            section.enabled = match value {
                Value::Bool(b) => *b,
                Value::Null => section.enabled,
                _ => return Err(invalid(path, "true or false")),
            }
        }
        "max_total_mib" => {
            if let Some(mib) = ranged(value, path, 0, MAX_STORE_MIB)? {
                section.max_total_bytes = mib * MIB;
            }
        }
        "min_free_mib" => {
            if let Some(mib) = ranged(value, path, 0, MAX_MIN_FREE_MIB)? {
                section.min_free_bytes = mib * MIB;
            }
        }
        "max_streams" => {
            if let Some(n) = ranged(value, path, 1, u64::try_from(MAX_MAX_STREAMS).unwrap_or(u64::MAX))? {
                section.max_streams = usize::try_from(n).unwrap_or(usize::MAX);
            }
        }
        other => return key(&mut section.settings, other, value, path),
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use crate::config::parse;

    #[test]
    fn disabled_and_empty_by_default() {
        let (config, said) = parse("").unwrap();
        assert!(!config.record.enabled);
        assert!(config.record.streams.is_empty());
        assert!(said.is_empty());
    }

    #[test]
    fn the_settings_of_3_3_are_read() {
        let (config, said) = parse(
            "record:
  enabled: true
  format: mpegts
  path: ./rec/%path
  part_ms: 500
  max_part_mib: 8
  segment_seconds: 60
  delete_after_seconds: 120
  max_stream_mib: 1024
  max_total_mib: 4096
  min_free_mib: 100
  max_streams: 4
  fsync: segment
  want: video
",
        )
        .unwrap();
        assert!(said.is_empty(), "{said:?}");
        assert!(config.record.enabled);
        assert_eq!(config.record.settings.format, oxrtc_record::Format::MpegTs);
        assert_eq!(config.record.settings.path, "./rec/%path");
        assert_eq!(config.record.settings.part, std::time::Duration::from_millis(500));
        assert_eq!(config.record.settings.max_part_bytes, 8 * 1024 * 1024);
        assert_eq!(config.record.settings.segment, std::time::Duration::from_secs(60));
        assert_eq!(config.record.settings.delete_after, std::time::Duration::from_secs(120));
        assert_eq!(config.record.settings.max_stream_bytes, 1024 * 1024 * 1024);
        assert_eq!(config.record.max_total_bytes, 4096 * 1024 * 1024);
        assert_eq!(config.record.min_free_bytes, 100 * 1024 * 1024);
        assert_eq!(config.record.max_streams, 4);
        assert_eq!(config.record.settings.fsync, oxrtc_record::Fsync::Segment);
        assert_eq!(config.record.settings.want, "video");
    }

    #[test]
    fn a_value_out_of_range_names_the_key_and_never_itself() {
        let error = parse("record:\n  part_ms: 99999\n").unwrap_err().to_string();
        assert!(error.contains("record.part_ms") && error.contains("100 to 10000"), "{error}");
    }

    #[test]
    fn a_bad_want_names_the_key() {
        let error = parse("record:\n  want: not+a+query\n").unwrap_err().to_string();
        assert!(error.contains("record.want"), "{error}");
    }

    #[test]
    fn a_retention_shorter_than_a_segment_is_refused_at_load() {
        let error = parse("record:\n  segment_seconds: 60\n  delete_after_seconds: 30\n").unwrap_err().to_string();
        assert!(error.contains("record"), "{error}");
    }

    #[test]
    fn an_unknown_key_is_warned_about() {
        let (_, said) = parse("record:\n  speed: 1\n").unwrap();
        assert_eq!(said, ["unknown key record.speed ignored"]);
    }
}
