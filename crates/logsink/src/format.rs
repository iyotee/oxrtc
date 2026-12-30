//! The four ways one event is written: `text`, `color`, `json` and `jsonl`.
//!
//! Every builder returns one line, without its line break: every control
//! character of every piece becomes a space (no source can forge a second
//! line), the message is at most [`MAX_MESSAGE_BYTES`], a value
//! [`MAX_VALUE_BYTES`] and a line carries at most [`MAX_FIELDS`] fields (the
//! bounds of [`crate::line`], which the text line shares). Every piece (the
//! module, the message, each field's name and value) goes through the
//! caller's [`Scrub`] first, so a secret it knows never reaches a sink; the
//! scrubber is the caller's because it alone knows the secrets, and this
//! crate has no oxrtc crate in its graph.
//!
//! | Format | The line | Whose |
//! |---|---|---|
//! | `text` | `HH:MM:SS.mmm INF [rtsp] listen addr=127.0.0.1:8554` | go2rtc's console, which openIVR parses (the level is the second word) |
//! | `color` | the same with go2rtc's console colours | go2rtc's `format: color` |
//! | `json` | `{"level":"info","addr":"127.0.0.1:8554","time":1797266188429,"module":"rtsp","message":"[rtsp] listen"}` | go2rtc's zerolog line, plus `module` |
//! | `jsonl` | `{"timestamp":"2026-12-14T17:36:28.429+01:00","level":"INF","message":"[RTSP] listen addr=127.0.0.1:8554"}` | MediaMTX's structured line |

use std::borrow::Cow;
use std::fmt::Write as _;

use tracing_core::Level;

use crate::line::{
    MAX_FIELDS, MAX_MESSAGE_BYTES, MAX_MODULE_BYTES, MAX_VALUE_BYTES, level_name, level_word, push_line, push_value,
};
use crate::time::{Stamp, TimeStyle};

/// What hides the secrets of a piece of text; the identity when there are
/// none. It may return the text itself (borrowed) when nothing was hidden.
pub type Scrub<'a> = &'a dyn for<'x> Fn(&'x str) -> Cow<'x, str>;

/// No secret known: the text as it is.
pub fn unscrubbed(text: &str) -> Cow<'_, str> {
    Cow::Borrowed(text)
}

/// A line's layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Format {
    /// go2rtc's console line, plain.
    #[default]
    Text,
    /// The console line with go2rtc's colours.
    Color,
    /// go2rtc's JSON line, plus `module`.
    Json,
    /// MediaMTX's structured line.
    Jsonl,
}

impl Format {
    /// The names `log.format` takes, for the message that refuses another.
    pub const NAMES: &'static str = "text, color, json, jsonl or empty";

    /// Reads a `log.format` that is not empty (the empty value is the
    /// caller's to resolve: colour on a terminal, plain otherwise).
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "text" | "console" | "plain" => Some(Self::Text),
            "color" | "colour" => Some(Self::Color),
            "json" => Some(Self::Json),
            "jsonl" => Some(Self::Jsonl),
            _ => None,
        }
    }

    /// What a [`TimeStyle::Default`] shows in this layout.
    pub fn default_time(self) -> TimeStyle {
        match self {
            Self::Text | Self::Color => TimeStyle::Default,
            Self::Json => TimeStyle::UnixMs,
            Self::Jsonl => TimeStyle::Rfc3339,
        }
    }
}

/// One event: what a line is made of.
#[derive(Debug, Clone, Copy)]
pub struct Event<'a> {
    /// The level.
    pub level: Level,
    /// The module (`rtsp`), without its brackets.
    pub module: &'a str,
    /// The message, without the `[module]` prefix.
    pub message: &'a str,
    /// The other fields, in the order they were written.
    pub fields: &'a [(&'a str, String)],
}

/// The pieces of an event after the scrub, before any bound.
struct Scrubbed<'a> {
    module: Cow<'a, str>,
    message: Cow<'a, str>,
    fields: Vec<(Cow<'a, str>, Cow<'a, str>)>,
}

fn scrubbed<'a>(event: &Event<'a>, scrub: Scrub<'_>) -> Scrubbed<'a> {
    Scrubbed {
        module: scrub(event.module),
        message: scrub(event.message),
        fields: event.fields.iter().take(MAX_FIELDS).map(|(name, value)| (scrub(name), scrub(value))).collect(),
    }
}

/// `layout`'s line of `event` at `stamp`, shown as `time` says.
pub fn render(layout: Format, time: TimeStyle, stamp: Stamp, event: &Event<'_>, scrub: Scrub<'_>) -> String {
    match layout {
        Format::Text => text(time, stamp, event, scrub),
        Format::Color => color(time, stamp, event, scrub),
        Format::Json => json(time, stamp, event, scrub),
        Format::Jsonl => jsonl(time, stamp, event, scrub),
    }
}

/// go2rtc's console line: `TIME LVL [module] message key=value`.
pub fn text(time: TimeStyle, stamp: Stamp, event: &Event<'_>, scrub: Scrub<'_>) -> String {
    let pieces = scrubbed(event, scrub);
    let shown = stamp.show(time, Format::Text.default_time());
    let mut out = String::with_capacity(64 + pieces.message.len());
    if let Some(shown) = shown {
        out.push_str(&shown);
        out.push(' ');
    }
    out.push_str(level_word(event.level));
    out.push_str(" [");
    push_line(&mut out, &pieces.module, MAX_MODULE_BYTES);
    out.push_str("] ");
    push_line(&mut out, &pieces.message, MAX_MESSAGE_BYTES);
    for (name, value) in &pieces.fields {
        out.push(' ');
        push_line(&mut out, name, MAX_VALUE_BYTES);
        out.push('=');
        push_value(&mut out, value);
    }
    out
}

/// What go2rtc's console writer paints a level with (measured on 1.9.15:
/// trace blue, debug nothing, info green, warn yellow, error red).
fn level_color(level: Level) -> Option<u8> {
    match level {
        Level::TRACE => Some(34),
        Level::DEBUG => None,
        Level::INFO => Some(32),
        Level::WARN => Some(33),
        Level::ERROR => Some(31),
    }
}

/// `text` painted as go2rtc's console does: the time dark grey, the level
/// by its colour, the message (module included) bold, each field name cyan.
pub fn color(time: TimeStyle, stamp: Stamp, event: &Event<'_>, scrub: Scrub<'_>) -> String {
    let pieces = scrubbed(event, scrub);
    let mut out = String::with_capacity(96 + pieces.message.len());
    if let Some(shown) = stamp.show(time, Format::Color.default_time()) {
        let _ = write!(out, "\u{1b}[90m{shown}\u{1b}[0m ");
    }
    match level_color(event.level) {
        Some(code) => {
            let _ = write!(out, "\u{1b}[{code}m{}\u{1b}[0m", level_word(event.level));
        }
        None => out.push_str(level_word(event.level)),
    }
    out.push_str(" \u{1b}[1m[");
    push_line(&mut out, &pieces.module, MAX_MODULE_BYTES);
    out.push_str("] ");
    push_line(&mut out, &pieces.message, MAX_MESSAGE_BYTES);
    out.push_str("\u{1b}[0m");
    for (name, value) in &pieces.fields {
        out.push_str(" \u{1b}[36m");
        push_line(&mut out, name, MAX_VALUE_BYTES);
        out.push_str("=\u{1b}[0m");
        push_value(&mut out, value);
    }
    out
}

/// `line` without the colours [`color`] painted: what a destination that is
/// not a terminal is given when the colour was chosen for another one. The
/// painter's sequences are the only escapes a line can hold (every piece has
/// its control characters blanked first), so this removes exactly them.
pub fn unpainted(line: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(line.len());
    let mut painting = false;
    for &byte in line {
        match (painting, byte) {
            (true, b'm') => painting = false,
            (true, _) => {}
            (false, 0x1b) => painting = true,
            (false, _) => out.push(byte),
        }
    }
    out
}

/// Writes `text` as the inside of a JSON string: one line, bounded, with
/// `"` and `\` escaped.
fn push_json(out: &mut String, text: &str, limit: usize) {
    let mut clean = String::new();
    push_line(&mut clean, text, limit);
    for c in clean.chars() {
        if c == '"' || c == '\\' {
            out.push('\\');
        }
        out.push(c);
    }
}

/// The keys zerolog writes itself; a field of the same name would be a
/// second key of the same name, so its name is prefixed.
const RESERVED: [&str; 4] = ["level", "time", "message", "module"];

/// go2rtc's zerolog line byte for byte (measured on 1.9.15: the level word
/// in full, the fields flat in the order they were written, `time` as the
/// number or string `log.time` names, the module as the message's `[module]`
/// prefix), with `"module":"rtsp"` added after `time` so a collector filters
/// without parsing the message. A field named `level`, `time`, `message` or
/// `module` is prefixed `field_`; a name met twice keeps its first value.
pub fn json(time: TimeStyle, stamp: Stamp, event: &Event<'_>, scrub: Scrub<'_>) -> String {
    let pieces = scrubbed(event, scrub);
    let mut out = String::with_capacity(128 + pieces.message.len());
    out.push_str("{\"level\":\"");
    out.push_str(level_name(event.level));
    out.push('"');
    let mut seen: Vec<String> = Vec::with_capacity(pieces.fields.len());
    for (name, value) in &pieces.fields {
        let mut key = String::new();
        if RESERVED.contains(&name.as_ref()) {
            key.push_str("field_");
        }
        push_line(&mut key, name, MAX_VALUE_BYTES);
        if seen.contains(&key) || RESERVED.contains(&key.as_str()) {
            continue;
        }
        out.push_str(",\"");
        push_json(&mut out, &key, MAX_VALUE_BYTES * 2);
        out.push_str("\":\"");
        push_json(&mut out, value, MAX_VALUE_BYTES);
        out.push('"');
        seen.push(key);
    }
    let style = if time == TimeStyle::Default { Format::Json.default_time() } else { time };
    if let Some(number) = stamp.number(style) {
        let _ = write!(out, ",\"time\":{number}");
    } else if style == TimeStyle::Rfc3339 {
        let _ = write!(out, ",\"time\":\"{}\"", stamp.rfc3339());
    }
    out.push_str(",\"module\":\"");
    push_json(&mut out, &pieces.module, MAX_MODULE_BYTES);
    out.push_str("\",\"message\":\"[");
    push_json(&mut out, &pieces.module, MAX_MODULE_BYTES);
    out.push_str("] ");
    push_json(&mut out, &pieces.message, MAX_MESSAGE_BYTES);
    out.push_str("\"}");
    out
}

/// MediaMTX's structured line, so that a pipeline written for it (Loki,
/// Logstash) reads oxrtc's output unchanged: `timestamp` (RFC 3339 with the
/// offset, the fraction as Go writes it), `level` as its three letters
/// (`DEB`, `INF`, `WAR`, `ERR`; oxrtc's own trace is `TRC`) and `message`
/// with the module in capitals as its prefix (`[RTSP] ...`). MediaMTX has no
/// fields, so they follow the message as `key=value`. `log.time` does not
/// apply: the key is `timestamp` and it is always RFC 3339.
pub fn jsonl(_time: TimeStyle, stamp: Stamp, event: &Event<'_>, scrub: Scrub<'_>) -> String {
    let pieces = scrubbed(event, scrub);
    let mut out = String::with_capacity(128 + pieces.message.len());
    let _ = write!(
        out,
        "{{\"timestamp\":\"{}\",\"level\":\"{}\",\"message\":\"[",
        stamp.rfc3339(),
        jsonl_word(event.level)
    );
    let mut module = String::new();
    push_line(&mut module, &pieces.module, MAX_MODULE_BYTES);
    push_json(&mut out, &module.to_uppercase(), MAX_MODULE_BYTES * 2);
    out.push_str("] ");
    push_json(&mut out, &pieces.message, MAX_MESSAGE_BYTES);
    for (name, value) in &pieces.fields {
        out.push(' ');
        push_json(&mut out, name, MAX_VALUE_BYTES);
        out.push('=');
        let mut shown = String::new();
        push_value(&mut shown, value);
        push_json(&mut out, &shown, MAX_VALUE_BYTES * 2);
    }
    out.push_str("\"}");
    out
}

/// MediaMTX's level word (`writeLevel`).
fn jsonl_word(level: Level) -> &'static str {
    match level {
        Level::TRACE => "TRC",
        Level::DEBUG => "DEB",
        Level::INFO => "INF",
        Level::WARN => "WAR",
        Level::ERROR => "ERR",
    }
}

#[cfg(test)]
#[path = "format_tests.rs"]
mod tests;
