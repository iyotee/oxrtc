//! The bodies of the recordings of a whole server: MediaMTX 1.21.3's control
//! API v3 (`/v3/recordings/list` and `/v3/recordings/get/{name}`), which
//! oxrtc answers at `GET /api/recordings` and `/api/recordings/segments`
//! with fields of its own beside the ones MediaMTX has.

use std::fmt::Write as _;

use crate::catalog::{FileSegment, StreamSummary};
use crate::go;

/// One stream of a page: its summary, the files shown, and how many files
/// the stream has (more than shown when the page was cut to its bound).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamPage {
    /// What the catalog keeps of the stream.
    pub summary: StreamSummary,
    /// The files written into the answer, oldest first.
    pub shown: Vec<FileSegment>,
}

/// The `segments` array of a stream: `{"start":..,"duration":..}` per file,
/// `null` for a duration the file does not give.
pub fn segments_array(files: &[FileSegment], out: &mut String) {
    out.push('[');
    for (at, file) in files.iter().enumerate() {
        if at > 0 {
            out.push(',');
        }
        out.push_str("{\"start\":");
        go::json_string(&file.start.to_string(), out);
        out.push_str(",\"duration\":");
        match file.duration {
            Some(duration) => out.push_str(&go::json_number(duration.as_secs_f64())),
            None => out.push_str("null"),
        }
        out.push('}');
    }
    out.push(']');
}

/// `GET /api/recordings`: `{"itemCount":..,"pageCount":..,"items":[..]}`.
/// Each item is MediaMTX's `{"name","segments"}` with oxrtc's `recording`,
/// `bytes`, `first`, `last` and `segmentCount` (the files the stream has,
/// whatever `segments` shows).
pub fn streams_json(item_count: usize, page_count: usize, items: &[StreamPage]) -> String {
    let mut out = String::new();
    // Writing to a string does not fail.
    let _ = write!(out, "{{\"itemCount\":{item_count},\"pageCount\":{page_count},\"items\":[");
    for (at, item) in items.iter().enumerate() {
        if at > 0 {
            out.push(',');
        }
        let summary = &item.summary;
        out.push_str("{\"name\":");
        go::json_string(&summary.name, &mut out);
        let _ = write!(out, ",\"recording\":{},\"bytes\":{}", summary.recording, summary.bytes);
        for (key, time) in [("first", summary.first), ("last", summary.last)] {
            let _ = write!(out, ",\"{key}\":");
            match time {
                Some(time) => go::json_string(&time.to_string(), &mut out),
                None => out.push_str("null"),
            }
        }
        let _ = write!(out, ",\"segmentCount\":{},\"segments\":", summary.segments);
        segments_array(&item.shown, &mut out);
        out.push('}');
    }
    out.push_str("]}");
    out
}

/// `GET /api/recordings/segments`: `{"name":..,"segments":[..]}`, MediaMTX's
/// `/v3/recordings/get/{name}`, with `segmentCount` beside them.
pub fn segments_json(name: &str, total: usize, shown: &[FileSegment]) -> String {
    let mut out = String::from("{\"name\":");
    go::json_string(name, &mut out);
    let _ = write!(out, ",\"segmentCount\":{total},\"segments\":");
    segments_array(shown, &mut out);
    out.push('}');
    out
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::time::WallTime;

    fn at(text: &str) -> WallTime {
        WallTime::parse(text.as_bytes()).unwrap_or_else(|e| unreachable!("{e}"))
    }

    fn files() -> Vec<FileSegment> {
        vec![
            FileSegment { start: at("2026-12-01T12:23:52.298065+01:00"), duration: Some(Duration::from_millis(4123)) },
            FileSegment { start: at("2026-12-01T12:23:56.421Z"), duration: None },
        ]
    }

    #[test]
    fn a_segment_is_mediamtxs_pair_and_an_unknown_duration_is_null() {
        let mut out = String::new();
        segments_array(&files(), &mut out);
        assert_eq!(
            out,
            r#"[{"start":"2026-12-01T12:23:52.298065+01:00","duration":4.123},{"start":"2026-12-01T12:23:56.421Z","duration":null}]"#
        );
        out.clear();
        segments_array(&[], &mut out);
        assert_eq!(out, "[]");
    }

    #[test]
    fn the_list_of_streams_has_mediamtxs_keys_and_oxrtcs() {
        let summary = StreamSummary {
            name: "cam".to_owned(),
            recording: true,
            bytes: 1_234,
            segments: 5,
            first: Some(at("2026-12-01T12:23:52.298065+01:00")),
            last: None,
        };
        let page = StreamPage { summary, shown: files() };
        let body = streams_json(7, 2, &[page]);
        assert!(body.starts_with(r#"{"itemCount":7,"pageCount":2,"items":[{"name":"cam","recording":true,"bytes":1234,"first":"2026-12-01T12:23:52.298065+01:00","last":null,"segmentCount":5,"segments":[{"#));
        assert!(body.ends_with("}]}"));
        assert_eq!(streams_json(0, 0, &[]), r#"{"itemCount":0,"pageCount":0,"items":[]}"#);
    }

    #[test]
    fn the_segments_of_one_stream() {
        assert_eq!(segments_json("a<b", 0, &[]), r#"{"name":"a\u003cb","segmentCount":0,"segments":[]}"#);
        let body = segments_json("cam", 9, &files());
        assert!(body.starts_with(r#"{"name":"cam","segmentCount":9,"segments":[{"start""#));
    }
}
