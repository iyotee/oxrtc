//! What a metric name, a label name and a label value may be.
//!
//! Prometheus' text format and OpenMetrics agree on the grammar of names; a
//! label *value* may hold any text, but a stream name, a user agent or a
//! query is chosen by whoever connects, so the value is cut and cleaned here
//! before it can reach a page (`THREAT_MODEL.md`: label injection).

use std::borrow::Cow;

/// Labels on one series (the bound `F21O1` fixes for a `MetricSink`).
pub const MAX_LABELS: usize = 8;
/// Bytes of one label value; a longer one is cut on a character boundary.
pub const MAX_LABEL_VALUE: usize = 256;
/// Bytes of a metric or label name.
pub const MAX_NAME: usize = 200;
/// Bytes of a `# HELP` text; a longer one is cut.
pub const MAX_HELP: usize = 1024;

/// `[a-zA-Z_:][a-zA-Z0-9_:]*`, at most [`MAX_NAME`] bytes.
#[must_use]
pub fn is_metric_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    name.len() <= MAX_NAME
        && (first.is_ascii_alphabetic() || first == b'_' || first == b':')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b':')
}

/// `[a-zA-Z_][a-zA-Z0-9_]*`, not starting with `__` (reserved by
/// Prometheus), at most [`MAX_NAME`] bytes.
#[must_use]
pub fn is_label_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    name.len() <= MAX_NAME
        && (first.is_ascii_alphabetic() || first == b'_')
        && !name.starts_with("__")
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// A label value or help text as it will be written: cut to `max` bytes on
/// a character boundary, and every control character but the tab and the
/// line feed (which the writer escapes) turned into U+FFFD, so that a page
/// is one sample per line whatever a client chose to call itself.
#[must_use]
pub fn clean(text: &str, max: usize) -> Cow<'_, str> {
    let cut = cut_at(text, max);
    if cut.chars().any(is_unwritable) {
        Cow::Owned(cut.chars().map(|c| if is_unwritable(c) { '\u{fffd}' } else { c }).collect())
    } else {
        Cow::Borrowed(cut)
    }
}

fn is_unwritable(c: char) -> bool {
    c.is_control() && c != '\t' && c != '\n'
}

/// The longest prefix of `text` of at most `max` bytes that ends on a
/// character boundary.
#[must_use]
pub fn cut_at(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text.get(..end).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metric_names_follow_the_grammar() {
        for good in ["a", "_a", ":a", "paths_inbound_bytes", "a:b_c9", "oxrtc_x_total"] {
            assert!(is_metric_name(good), "{good}");
        }
        for bad in ["", "9a", "a-b", "a b", "a.b", "é", "a\n", &"x".repeat(MAX_NAME + 1)] {
            assert!(!is_metric_name(bad), "{bad:?}");
        }
    }

    #[test]
    fn label_names_exclude_colons_and_the_reserved_prefix() {
        for good in ["a", "_a", "readerType", "remoteAddr", "le", "a9"] {
            assert!(is_label_name(good), "{good}");
        }
        for bad in ["", "9a", "a:b", "__name__", "__", "a-b", "é"] {
            assert!(!is_label_name(bad), "{bad:?}");
        }
    }

    #[test]
    fn a_value_is_cut_on_a_character_boundary() {
        let text = "a\u{e9}".repeat(300);
        let cut = clean(&text, MAX_LABEL_VALUE);
        assert!(cut.len() <= MAX_LABEL_VALUE);
        assert!(text.starts_with(cut.as_ref()));
        assert_eq!(clean("abc", 256), "abc");
        // 3-byte character straddling the bound
        assert_eq!(cut_at("ab\u{20ac}", 3), "ab");
        assert_eq!(cut_at("\u{20ac}", 2), "");
    }

    #[test]
    fn control_characters_are_replaced_but_tab_and_line_feed_stay() {
        assert_eq!(clean("a\u{0}b\rc\u{1b}d", 256), "a\u{fffd}b\u{fffd}c\u{fffd}d");
        assert_eq!(clean("a\tb\nc", 256), "a\tb\nc");
        assert_eq!(clean("\u{85}", 256), "\u{fffd}");
    }
}
