//! `publish:` (go2rtc's): where each stream is pushed, one destination or a
//! list of them a stream name, and the bounds of pushes (oxrtc only, D87).
//!
//! A destination holds a stream key: the [`Debug`] form hides it, and an error
//! names the key of the file, never its value. Which schemes can be pushed to
//! is the server's to say when it adds the pushes: this file knows none.

use std::fmt;

use oxrtc_core::SourceSpec;
use serde_norway::Value;

use super::ConfigError;
use super::yaml::{count, string_list};

/// `publish:`.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct PublishSection {
    /// The destinations of each stream named, in file order. The stream need
    /// not exist: its pushes wait for it.
    pub pushes: Vec<(String, Vec<String>)>,
    /// `publish.max_per_stream`: pushes of one stream; `None` is the core's
    /// default.
    pub max_per_stream: Option<usize>,
    /// `publish.max_total`: pushes of the server; `None` is the core's
    /// default.
    pub max_total: Option<usize>,
}

impl PublishSection {
    /// The core's push limits with this section over them.
    pub fn limits(&self) -> oxrtc_core::PushLimits {
        let defaults = oxrtc_core::PushLimits::default();
        oxrtc_core::PushLimits {
            max_per_stream: self.max_per_stream.unwrap_or(defaults.max_per_stream),
            max_total: self.max_total.unwrap_or(defaults.max_total),
            ..defaults
        }
    }
}

impl fmt::Debug for PublishSection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let hidden = |destination: &String| {
            SourceSpec::parse(destination).map_or_else(|_| "***".to_owned(), |spec| spec.redacted())
        };
        let pushes: Vec<(&str, Vec<String>)> =
            self.pushes.iter().map(|(name, to)| (name.as_str(), to.iter().map(hidden).collect())).collect();
        f.debug_struct("PublishSection")
            .field("pushes", &pushes)
            .field("max_per_stream", &self.max_per_stream)
            .field("max_total", &self.max_total)
            .finish()
    }
}

/// Reads `publish.<key>`: one of the two bounds, else a stream's name and its
/// destinations. A stream may be named as a bound is: a text or a list under
/// that key is its destinations.
pub(super) fn key(publish: &mut PublishSection, key: &str, value: &Value, path: &str) -> Result<(), ConfigError> {
    if matches!(value, Value::String(_) | Value::Sequence(_)) {
        return stream(publish, key, value, path);
    }
    match key {
        "max_per_stream" => publish.max_per_stream = count(value, path)?,
        "max_total" => publish.max_total = count(value, path)?,
        name => stream(publish, name, value, path)?,
    }
    Ok(())
}

/// A stream's destinations; none is no entry.
fn stream(publish: &mut PublishSection, name: &str, value: &Value, path: &str) -> Result<(), ConfigError> {
    let to = string_list(value, path)?;
    if !to.is_empty() {
        publish.pushes.push((name.to_owned(), to));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::parse;

    fn section(text: &str) -> PublishSection {
        let (config, warnings) = parse(text).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        config.publish
    }

    #[test]
    fn go2rtcs_shapes_one_destination_or_a_list() {
        let publish = section(
            "publish:\n  porch: rtmp://a.example/live2/k1\n  yard:\n    - rtmps://b.example/app/k2\n    - \
             rtmp://c.example/live/k3\n  gone:\n  empty: []\n",
        );
        assert_eq!(
            publish.pushes,
            vec![
                ("porch".to_owned(), vec!["rtmp://a.example/live2/k1".to_owned()]),
                ("yard".to_owned(), vec!["rtmps://b.example/app/k2".to_owned(), "rtmp://c.example/live/k3".to_owned()]),
            ]
        );
        assert_eq!(publish.limits(), oxrtc_core::PushLimits::default());
    }

    #[test]
    fn the_bounds_are_over_the_cores() {
        let publish = section("publish:\n  max_per_stream: 2\n  max_total: 5\n");
        assert!(publish.pushes.is_empty());
        let limits = publish.limits();
        assert_eq!((limits.max_per_stream, limits.max_total), (2, 5));
        assert_eq!(limits.retry_max, oxrtc_core::PushLimits::default().retry_max);
        assert_eq!(section("publish:\n  max_total:\n"), PublishSection::default());
    }

    #[test]
    fn a_stream_named_as_a_bound_is_a_stream() {
        let publish = section("publish:\n  max_total: rtmp://a.example/live/k\n  max_per_stream: [rtmp://b/c/d]\n");
        assert_eq!(publish.pushes.len(), 2);
        assert_eq!((publish.max_per_stream, publish.max_total), (None, None));
    }

    #[test]
    fn a_bad_value_names_its_key_and_not_its_value() {
        for (text, key) in [
            ("publish: {max_total: 0}", "publish.max_total"),
            ("publish: {max_per_stream: true}", "publish.max_per_stream"),
            ("publish: {porch: {url: hunter2}}", "publish.porch"),
            ("publish: [hunter2]", "publish"),
        ] {
            let shown = parse(text).err().map(|e| e.to_string()).unwrap_or_default();
            assert!(shown.contains(key), "{text}: {shown}");
            assert!(!shown.contains("hunter2"), "{shown}");
        }
    }

    #[test]
    fn no_stream_key_is_in_the_debug_form() {
        let (config, _) = parse(
            "publish:\n  porch:\n    - rtmp://a.example/live2/abcd-efgh-ijkl\n    - \
             rtmps://u:hunter2@b.example/app/live_123_QRSTUV?key=zzzzzz\n    - not-a-url-abcd-efgh\n",
        )
        .unwrap();
        let shown = format!("{config:?}");
        for secret in ["abcd-efgh", "hunter2", "live_123_QRSTUV", "zzzzzz"] {
            assert!(!shown.contains(secret), "{secret}: {shown}");
        }
        assert!(shown.contains("rtmp://a.example/live2/***"), "{shown}");
    }
}
