//! What a scraper asks for in its headers: the format (`Accept`) and
//! whether it takes gzip (`Accept-Encoding`).
//!
//! MediaMTX ignores both (plain text, never compressed). oxrtc answers
//! OpenMetrics only to a client that prefers it (Prometheus does, by `q`),
//! and answers any other `Accept`, a wrong one included, with the 0.0.4 text
//! rather than a 406: a scrape that fails on a header is a gap in a graph.

use crate::text::Format;

/// Bytes of a header read; a longer one is ignored (the defaults apply).
pub const MAX_HEADER: usize = 4096;
/// Entries of a header read.
pub const MAX_ENTRIES: usize = 32;

/// The format an `Accept` header prefers.
#[must_use]
pub fn format_for(accept: Option<&str>) -> Format {
    let Some(accept) = accept.filter(|a| a.len() <= MAX_HEADER) else {
        return Format::Prometheus;
    };
    let mut open_metrics = 0.0_f32;
    let mut text = 0.0_f32;
    for entry in accept.split(',').take(MAX_ENTRIES) {
        let mut parts = entry.split(';');
        let media = parts.next().unwrap_or_default().trim().to_ascii_lowercase();
        let mut q = 1.0_f32;
        let mut version = None;
        for param in parts {
            let Some((key, value)) = param.split_once('=') else {
                continue;
            };
            let (key, value) = (key.trim().to_ascii_lowercase(), value.trim().trim_matches('"'));
            match key.as_str() {
                "q" => q = value.parse::<f32>().ok().filter(|q| (0.0..=1.0).contains(q)).unwrap_or(0.0),
                "version" => version = Some(value.to_owned()),
                _ => {}
            }
        }
        match media.as_str() {
            "application/openmetrics-text" if matches!(version.as_deref(), None | Some("1.0.0" | "0.0.1")) => {
                open_metrics = open_metrics.max(q);
            }
            // Prometheus 3 names its new text version 1.0.0; the page it
            // reads from the 0.0.4 writer is the same text.
            "text/plain" | "text/*" | "*/*" => text = text.max(q),
            _ => {}
        }
    }
    if open_metrics > text { Format::OpenMetrics } else { Format::Prometheus }
}

/// Whether an `Accept-Encoding` header takes `gzip` (or `x-gzip`, or `*`)
/// with a `q` above zero.
#[must_use]
pub fn wants_gzip(accept_encoding: Option<&str>) -> bool {
    let Some(header) = accept_encoding.filter(|h| h.len() <= MAX_HEADER) else {
        return false;
    };
    let mut gzip: Option<bool> = None;
    let mut star = false;
    for entry in header.split(',').take(MAX_ENTRIES) {
        let mut parts = entry.split(';');
        let coding = parts.next().unwrap_or_default().trim().to_ascii_lowercase();
        let ok = parts
            .find_map(|p| p.trim().strip_prefix("q=").or_else(|| p.trim().strip_prefix("Q=")))
            .is_none_or(|q| q.trim().parse::<f32>().is_ok_and(|q| q > 0.0));
        match coding.as_str() {
            "gzip" | "x-gzip" => gzip = Some(gzip.unwrap_or(false) || ok),
            "*" => star = ok,
            _ => {}
        }
    }
    gzip.unwrap_or(star)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROMETHEUS_3: &str = "application/openmetrics-text;version=1.0.0;escaping=allow-utf-8;q=0.6,\
        application/openmetrics-text;version=0.0.1;q=0.5,text/plain;version=1.0.0;escaping=allow-utf-8;q=0.4,\
        text/plain;version=0.0.4;q=0.3,*/*;q=0.2";

    #[test]
    fn prometheus_asks_for_openmetrics_by_q() {
        assert_eq!(format_for(Some(PROMETHEUS_3)), Format::OpenMetrics);
        assert_eq!(
            format_for(Some("application/openmetrics-text; version=1.0.0; q=0.5, text/plain; q=0.9")),
            Format::Prometheus
        );
    }

    #[test]
    fn anything_else_gets_the_text_format() {
        for accept in [None, Some(""), Some("*/*"), Some("text/plain"), Some("application/json"), Some("garbage;;q=")] {
            assert_eq!(format_for(accept), Format::Prometheus, "{accept:?}");
        }
        assert_eq!(format_for(Some("application/openmetrics-text")), Format::OpenMetrics);
        assert_eq!(format_for(Some("application/openmetrics-text; version=2.0.0")), Format::Prometheus);
        assert_eq!(format_for(Some("application/openmetrics-text; q=0")), Format::Prometheus);
        assert_eq!(format_for(Some(&"a,".repeat(MAX_HEADER))), Format::Prometheus);
    }

    #[test]
    fn entries_past_the_bound_are_not_read() {
        let late = format!("{}application/openmetrics-text", "x/y,".repeat(MAX_ENTRIES));
        assert_eq!(format_for(Some(&late)), Format::Prometheus);
    }

    #[test]
    fn gzip_needs_a_token_with_a_positive_q() {
        assert!(wants_gzip(Some("gzip")));
        assert!(wants_gzip(Some("deflate, GZIP;q=0.5")));
        assert!(wants_gzip(Some("*")));
        assert!(wants_gzip(Some("x-gzip")));
        assert!(!wants_gzip(Some("gzip;q=0")));
        assert!(!wants_gzip(Some("gzip;q=0, *")));
        assert!(!wants_gzip(Some("identity")));
        assert!(!wants_gzip(Some("*;q=0")));
        assert!(!wants_gzip(None));
        assert!(!wants_gzip(Some(&"gzip,".repeat(MAX_HEADER))));
    }
}
