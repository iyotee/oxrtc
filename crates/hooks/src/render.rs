//! Putting an event's values into a [`Template`].
//!
//! Each value is cut to [`MAX_VALUE_BYTES`] (at a character boundary) and then
//! encoded for where it lands, so that no value can end its component: a stream
//! named `a"b` is `a\"b` inside a JSON string, `a%22b` in a URL, `a%22b` in a
//! form, and `a b`-style control characters are spaces in a header.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use crate::template::{Context, Filter, Segment, Template, Var};

/// Longest value put into a template, in bytes, before it is encoded.
pub const MAX_VALUE_BYTES: usize = 1024;

/// The values of one delivery. A variable that was never set is empty, as an
/// unset environment variable is for MediaMTX's command.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Vars {
    values: BTreeMap<Var, String>,
}

impl Vars {
    /// No value at all.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets a value (the last one set wins).
    pub fn set(&mut self, var: Var, value: impl Into<String>) -> &mut Self {
        self.values.insert(var, value.into());
        self
    }

    /// Sets the groups `g1`, `g2`... a stream pattern captured; groups past
    /// the ninth are not variables.
    pub fn set_groups(&mut self, groups: &[String]) -> &mut Self {
        for (index, group) in groups.iter().take(9).enumerate() {
            if let Ok(n) = u8::try_from(index + 1) {
                self.values.insert(Var::Group(n), group.clone());
            }
        }
        self
    }

    /// The value, or an empty text.
    #[must_use]
    pub fn get(&self, var: Var) -> &str {
        self.values.get(&var).map_or("", String::as_str)
    }
}

/// Cuts at a character boundary.
fn cut(value: &str) -> &str {
    if value.len() <= MAX_VALUE_BYTES {
        return value;
    }
    let mut end = MAX_VALUE_BYTES;
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    &value[..end]
}

fn unreserved(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~')
}

/// Percent-encodes everything but the unreserved characters (RFC 3986).
#[must_use]
pub fn percent_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if unreserved(byte) {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// `application/x-www-form-urlencoded`: a space is `+`.
#[must_use]
pub fn form_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b' ' => out.push('+'),
            _ if unreserved(byte) => out.push(char::from(byte)),
            _ => {
                let _ = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

/// What Go's `url.QueryEscape` gives: MediaMTX's `MTX_QUERY` (measured:
/// `pq%3D1` for `?pq=1`).
#[must_use]
pub fn query_escape(value: &str) -> String {
    form_encode(value)
}

/// The inside of a JSON string.
#[must_use]
pub fn json_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if u32::from(c) < 0x20 || c == '\u{7f}' => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out
}

/// A header value: every control character is a space.
#[must_use]
pub fn header_safe(value: &str) -> String {
    value.chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
}

fn encode(value: &str, filter: Filter, context: Context) -> String {
    let value = cut(value);
    match (filter, context) {
        (Filter::Raw, _) => value.to_owned(),
        (Filter::Json, _) | (Filter::Context, Context::Json) => json_escape(value),
        (Filter::Url, _) | (Filter::Context, Context::Url) => percent_encode(value),
        (Filter::Context, Context::Form) => form_encode(value),
        (Filter::Context, Context::Header) => header_safe(value),
        (Filter::Context, Context::Text) => value.to_owned(),
    }
}

impl Template {
    /// The text with the values in. Infallible: a missing value is empty, a
    /// long one is cut, every one is encoded for the template's use.
    #[must_use]
    pub fn render(&self, vars: &Vars) -> String {
        let mut out = String::new();
        for segment in &self.segments {
            match segment {
                Segment::Text(text) => out.push_str(text),
                // MediaMTX hands a command the query already QueryEscape'd:
                // its characters are all safe wherever they land.
                Segment::Value { var: Var::Query, mtx: true, .. } => {
                    out.push_str(&query_escape(cut(vars.get(Var::Query))))
                }
                Segment::Value { var, filter, .. } => out.push_str(&encode(vars.get(*var), *filter, self.context())),
            }
        }
        out
    }
}

#[cfg(test)]
#[path = "render_tests.rs"]
mod tests;
