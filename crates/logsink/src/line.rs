//! Bounds and the go2rtc-shaped text line.
//!
//! One event is one line: every control character written here (a line
//! break included) becomes a space, so no field or message can forge a
//! second line, and every piece is capped, so one event cannot grow the log
//! without bound.

use std::fmt::Write as _;

use tracing_core::Level;

/// Longest message kept (bytes); the rest is cut.
pub const MAX_MESSAGE_BYTES: usize = 2048;
/// Most `key=value` fields written per line.
pub const MAX_FIELDS: usize = 16;
/// Longest field value kept (bytes).
pub const MAX_VALUE_BYTES: usize = 256;
/// Longest `[module]` kept (bytes).
pub const MAX_MODULE_BYTES: usize = 64;

/// go2rtc's three-letter level word (`INF`, `WRN`, ...).
pub fn level_word(level: Level) -> &'static str {
    match level {
        Level::TRACE => "TRC",
        Level::DEBUG => "DBG",
        Level::INFO => "INF",
        Level::WARN => "WRN",
        Level::ERROR => "ERR",
    }
}

/// go2rtc's lower-case level name, as its JSON lines and `log.level` show it.
pub fn level_name(level: Level) -> &'static str {
    match level {
        Level::TRACE => "trace",
        Level::DEBUG => "debug",
        Level::INFO => "info",
        Level::WARN => "warn",
        Level::ERROR => "error",
    }
}

/// Appends `text` to `out` on one line (line breaks and other control
/// characters become spaces: one event is one line, and no source can forge
/// one), at most `limit` bytes.
pub fn push_line(out: &mut String, text: &str, limit: usize) {
    let mut used = 0;
    for c in text.chars() {
        used += c.len_utf8();
        if used > limit {
            out.push('~');
            return;
        }
        // U+2028 and U+2029 end a line for Python's `splitlines` and for
        // browsers' JSON-as-script readers: one event stays one line there too.
        out.push(if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') { ' ' } else { c });
    }
}

/// A field value as go2rtc's console writer shows it: bare, or quoted when it
/// holds spaces, quotes or `=`, or is empty.
pub fn push_value(out: &mut String, value: &str) {
    let mut clean = String::new();
    push_line(&mut clean, value, MAX_VALUE_BYTES);
    if clean.is_empty() || clean.contains([' ', '"', '=']) {
        let _ = write!(out, "{clean:?}");
    } else {
        out.push_str(&clean);
    }
}

/// One bounded go2rtc-shaped text line, without its line break:
/// `TIME LVL [module] message key=value ...`. The caller has already
/// resolved `module` and stripped it from `message` when the source named
/// itself (`apps/oxrtc/src/logging/modules.rs`'s job, not this crate's: it
/// alone knows the running binary's module table).
pub fn build(time: &str, level: Level, module: &str, message: &str, fields: &[(&str, String)]) -> String {
    let mut out = String::with_capacity(64 + message.len());
    let _ = write!(out, "{time} {} [", level_word(level));
    push_line(&mut out, module, MAX_MODULE_BYTES);
    out.push_str("] ");
    push_line(&mut out, message, MAX_MESSAGE_BYTES);
    for (name, value) in fields {
        out.push(' ');
        push_line(&mut out, name, MAX_VALUE_BYTES);
        out.push('=');
        push_value(&mut out, value);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_has_no_control_character_whatever_the_input() {
        let out = build("00:00:00.000", Level::INFO, "evil\n00:00:00.000 ERR [api]", "m\r\nbye", &[]);
        assert!(!out.contains(['\n', '\r']), "{out}");
    }

    #[test]
    fn long_pieces_are_cut_with_a_marker() {
        let long_module = "m".repeat(10 * MAX_MODULE_BYTES);
        let line = build("t", Level::INFO, &long_module, "x", &[]);
        assert!(line.len() < MAX_MODULE_BYTES + 32, "{}", line.len());
        assert!(line.contains("m~]"), "{line}");
    }

    #[test]
    fn a_value_with_a_space_or_a_quote_is_quoted() {
        let mut out = String::new();
        push_value(&mut out, "a b");
        assert_eq!(out, "\"a b\"");
        out.clear();
        push_value(&mut out, "bare");
        assert_eq!(out, "bare");
        out.clear();
        push_value(&mut out, "");
        assert_eq!(out, "\"\"");
    }

    #[test]
    fn words_and_names_round_trip() {
        assert_eq!(level_word(Level::WARN), "WRN");
        assert_eq!(level_name(Level::WARN), "warn");
    }
}
