//! `preload:` (go2rtc 1.9.11's, `internal/streams/README.md`): streams held
//! open from the start, each with the query that says which tracks:
//!
//! ```yaml
//! preload:
//!   camera1:                       # video and audio, any codec
//!   camera2: "video"               # the picture alone
//!   camera3: "video=h264&audio=opus"
//! ```
//!
//! The value is read as the query of `PUT /api/preload` is, by
//! [`oxrtc_core::Want::from_query`]; one that cannot be is refused at the
//! read, naming the stream and never the value. At most [`MAX_PRELOADS`]
//! entries, a name of at most [`MAX_PRELOAD_NAME`] bytes and a query of at most
//! [`MAX_PRELOAD_QUERY`] bytes.

use serde_norway::Value;

use super::ConfigError;

/// Most entries `preload:` holds.
pub const MAX_PRELOADS: usize = 1024;
/// Longest name of a stream in `preload:`, in bytes (a stream's own bound).
pub const MAX_PRELOAD_NAME: usize = 128;
/// Longest query of an entry, in bytes.
pub const MAX_PRELOAD_QUERY: usize = 256;

/// `preload:`: stream name and query, in file order.
pub(super) fn parse(value: &Value) -> Result<Vec<(String, String)>, ConfigError> {
    let invalid = |what: String| ConfigError::Invalid(what);
    let map = match value {
        Value::Null => return Ok(Vec::new()),
        Value::Mapping(map) => map,
        _ => return Err(invalid("preload: expected a map".into())),
    };
    if map.len() > MAX_PRELOADS {
        return Err(invalid(format!("preload: at most {MAX_PRELOADS} streams")));
    }
    let mut out = Vec::with_capacity(map.len());
    for (name, query) in map {
        let Some(name) = name.as_str() else { return Err(invalid("preload: a stream name is a string".into())) };
        let shown: String = name.chars().filter(|c| !c.is_control()).take(64).collect();
        if name.is_empty() || name.len() > MAX_PRELOAD_NAME {
            return Err(invalid(format!("preload.{shown}: a name of 1 to {MAX_PRELOAD_NAME} bytes")));
        }
        let query = match query {
            Value::Null => String::new(),
            Value::String(text) => text.clone(),
            _ => return Err(invalid(format!("preload.{shown}: expected a query such as \"video&audio\""))),
        };
        if query.len() > MAX_PRELOAD_QUERY {
            return Err(invalid(format!("preload.{shown}: a query of at most {MAX_PRELOAD_QUERY} bytes")));
        }
        if let Err(error) = oxrtc_core::Want::from_query(&query) {
            return Err(invalid(format!("preload.{shown}: {error}")));
        }
        out.push((name.to_owned(), query));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::parse as read;

    fn entries(yaml: &str) -> Vec<(String, String)> {
        read(yaml).unwrap().0.preload
    }

    #[test]
    fn go2rtcs_example_is_read_in_file_order() {
        let yaml = "preload:\n  camera1:\n  camera2: \"video\"\n  camera3: \"video=h264&audio=opus\"\n";
        let (config, warnings) = read(yaml).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(
            config.preload,
            [
                ("camera1".to_owned(), String::new()),
                ("camera2".to_owned(), "video".to_owned()),
                ("camera3".to_owned(), "video=h264&audio=opus".to_owned()),
            ]
        );
    }

    #[test]
    fn an_absent_or_empty_section_holds_nothing() {
        assert!(entries("api: {token: t}\n").is_empty());
        assert!(entries("preload:\n").is_empty());
        assert!(entries("preload: {}\n").is_empty());
    }

    #[test]
    fn the_section_is_bounded() {
        let many: String = (0..=MAX_PRELOADS).map(|i| format!("  c{i}:\n")).collect();
        assert!(read(&format!("preload:\n{many}")).is_err());
        let at_the_limit: String = (0..MAX_PRELOADS).map(|i| format!("  c{i}:\n")).collect();
        assert_eq!(entries(&format!("preload:\n{at_the_limit}")).len(), MAX_PRELOADS);
        let name = "n".repeat(MAX_PRELOAD_NAME);
        assert_eq!(entries(&format!("preload:\n  {name}: video\n")).len(), 1);
        assert!(read(&format!("preload:\n  {name}n: video\n")).is_err());
        let query = format!("video={}", "h264,".repeat(MAX_PRELOAD_QUERY / 5 - 1));
        assert!(query.len() <= MAX_PRELOAD_QUERY);
        assert_eq!(entries(&format!("preload:\n  a: \"{query}\"\n")).len(), 1);
        assert!(read(&format!("preload:\n  a: \"{query}h264,h264\"\n")).is_err());
    }

    #[test]
    fn a_wrong_shape_or_query_names_the_stream_and_never_the_value() {
        for (yaml, says) in [
            ("preload: [a, b]\n", "preload: expected a map"),
            ("preload:\n  cam: [video]\n", "preload.cam: expected a query"),
            ("preload:\n  cam: 5\n", "preload.cam: expected a query"),
            ("preload:\n  \"\": video\n", "a name of 1 to"),
            ("preload:\n  1: video\n", "a stream name is a string"),
            ("preload:\n  cam: \"video=nosuchcodec\"\n", "preload.cam:"),
            ("preload:\n  cam: \"video=opus\"\n", "preload.cam:"),
        ] {
            let error = read(yaml).unwrap_err().to_string();
            assert!(error.contains(says), "{yaml}: {error}");
        }
    }
}
