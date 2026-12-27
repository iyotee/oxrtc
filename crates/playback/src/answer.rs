//! The bodies of MediaMTX 1.21.3's playback server, byte for byte: the array
//! of `/list` and the object of an error.

use std::fmt::Write as _;

use crate::catalog::Span;
use crate::go;

pub use crate::go::query_escape;

/// `{"status":"error","error":"..."}`.
pub fn error_json(message: &str) -> String {
    let mut out = String::from("{\"status\":\"error\",\"error\":");
    go::json_string(message, &mut out);
    out.push('}');
    out
}

/// The array of a `list`: each span's `start`, its `duration` in seconds and
/// the `url` that gets it, `get` (an absolute address without a query) with
/// `duration`, `path` and `start`, as MediaMTX writes them.
pub fn list_json(spans: &[Span], get: &str, name: &str) -> String {
    let mut out = String::from("[");
    for (at, span) in spans.iter().enumerate() {
        if at > 0 {
            out.push(',');
        }
        let start = span.start.to_string();
        // Go's `Duration.Seconds`.
        let whole = span.duration.as_secs() as f64;
        let seconds = whole + f64::from(span.duration.subsec_nanos()) / 1e9;
        let mut url = format!("{get}?duration={seconds}&path=");
        go::query_escape(name, &mut url);
        url.push_str("&start=");
        go::query_escape(&start, &mut url);
        out.push_str("{\"start\":");
        go::json_string(&start, &mut out);
        // Writing to a string does not fail.
        let _ = write!(out, ",\"duration\":{},\"url\":", go::json_number(seconds));
        go::json_string(&url, &mut out);
        out.push('}');
    }
    out.push(']');
    out
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::time::WallTime;

    #[test]
    fn the_list_mediamtx_gave_for_three_segments() {
        // Measured on MediaMTX 1.21.3 (PLAN-F19-REC 2.2); its JSON writes `&`
        // as `\u0026`.
        let start = WallTime::parse(b"2026-12-01T12:23:52.298065+01:00").unwrap_or_else(|e| unreachable!("{e}"));
        let span = Span { start, duration: Duration::from_nanos(10_095_666_000) };
        let body = list_json(&[span], "http://127.0.0.1:35996/get", "cam");
        assert_eq!(
            body,
            concat!(
                r#"[{"start":"2026-12-01T12:23:52.298065+01:00","duration":10.095666,"#,
                r#""url":"http://127.0.0.1:35996/get?duration=10.095666\u0026path=cam\u0026"#,
                r#"start=2026-12-01T12%3A23%3A52.298065%2B01%3A00"}]"#
            )
        );
        let two = list_json(&[span, span], "http://h/get", "cam");
        assert_eq!(two.matches(r#""start":"#).count(), 2);
        assert!(two.contains("\"},{\"start\""));
        assert_eq!(list_json(&[], "http://h/get", "cam"), "[]");
    }

    #[test]
    fn an_error_is_mediamtxs_object() {
        assert_eq!(
            error_json("no recording segments found"),
            r#"{"status":"error","error":"no recording segments found"}"#
        );
        assert_eq!(error_json("a\"<"), "{\"status\":\"error\",\"error\":\"a\\\"\\u003c\"}");
    }
}
