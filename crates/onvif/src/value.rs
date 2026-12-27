//! What every typed parser of this crate shares (F18 OVA3): the error a typed
//! message fails with, the limits on what one answer may carry, the lenient
//! readers of the numbers and booleans cameras write, and the
//! namespace-agnostic child lookup the parsers use.
//!
//! The lookups ignore the namespace on purpose. A parser of what a camera
//! sends must read `tt:Name`, `trt:Name` and a bare `Name` the same, because
//! the cameras of the field do not agree on which of them a nested element is
//! in (the operation itself is still matched by namespace and local name, see
//! [`crate::op`]).

use crate::tree::Node;
use thiserror::Error;

/// Profiles read from one answer (the device serves up to 256).
pub const MAX_PROFILES: usize = 64;
/// Configurations (video or audio, sources or encoders) read from one answer.
pub const MAX_CONFIGS: usize = 64;
/// Services read from one `GetServices` answer.
pub const MAX_SERVICES: usize = 16;
/// Scopes read from one answer.
pub const MAX_SCOPES: usize = 128;
/// Entries (users, interfaces, DNS or NTP servers, protocols) per answer.
pub const MAX_ENTRIES: usize = 64;
/// The longest value an error message quotes.
const QUOTE: usize = 64;

/// Everything a typed message can fail on.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum Error {
    /// The body's element is not the operation this parser reads.
    #[error("wrong operation: wanted {expected}, got {got}")]
    WrongOperation {
        /// The operation's local name (with `Response` for an answer).
        expected: &'static str,
        /// What the body held, as `{ns}local`.
        got: String,
    },
    /// A required element or attribute is missing.
    #[error("missing {0}")]
    Missing(&'static str),
    /// A value that does not read as what the field holds.
    #[error("invalid {field}: {value:?}")]
    Invalid {
        /// The field.
        field: &'static str,
        /// The text found (cut at 64 bytes).
        value: String,
    },
}

impl Error {
    /// An [`Error::Invalid`] for `field`, quoting at most 64 bytes of `value`.
    pub fn invalid(field: &'static str, value: &str) -> Error {
        let value: String = value.chars().take(QUOTE).collect();
        Error::Invalid { field, value }
    }
}

/// The first `max` items of `iter`, and whether there were more.
pub fn limited<T>(iter: impl Iterator<Item = T>, max: usize) -> (Vec<T>, bool) {
    let mut items: Vec<T> = Vec::new();
    for item in iter {
        if items.len() >= max {
            return (items, true);
        }
        items.push(item);
    }
    (items, false)
}

/// A decimal number as a camera writes it: `30`, `30.000000`, `+5`, with
/// surrounding whitespace. Not NaN, not infinite.
pub fn parse_f64(text: &str) -> Option<f64> {
    let v: f64 = text.trim().parse().ok()?;
    v.is_finite().then_some(v)
}

/// A non-negative whole number, accepting the `30.000000` shape (rounded).
pub fn parse_u32(text: &str) -> Option<u32> {
    let v = parse_f64(text)?;
    if v < 0.0 || v > f64::from(u32::MAX) {
        return None;
    }
    // Checked just above: `v` is a finite value inside `u32`'s range.
    Some(v.round() as u32)
}

/// `true`, `1`, `false`, `0`, in any case, trimmed.
pub fn parse_bool(text: &str) -> Option<bool> {
    let t = text.trim();
    if t.eq_ignore_ascii_case("true") || t == "1" {
        Some(true)
    } else if t.eq_ignore_ascii_case("false") || t == "0" {
        Some(false)
    } else {
        None
    }
}

/// `true`/`false`, the way the ONVIF examples write a boolean.
pub fn bool_text(v: bool) -> &'static str {
    if v { "true" } else { "false" }
}

/// A number the way it is written back: `30` for a whole value, `29.97` else.
pub fn f64_text(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e12 { format!("{}", v as i64) } else { format!("{v}") }
}

/// Whether `s` can be written as an element or attribute name: ASCII
/// letters, digits, `_`, `-` and `.`, not starting with a digit.
pub fn is_name(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

/// A URI read from an answer: trimmed, with the tabs and line breaks a
/// pretty-printing camera puts inside it taken out, and a doubly escaped
/// `&amp;` (the XML reader gave `&amp;` back as text) folded to `&`.
pub fn clean_uri(text: &str) -> String {
    let compact: String = text.trim().chars().filter(|c| !matches!(c, '\r' | '\n' | '\t')).collect();
    compact.replace("&amp;", "&")
}

/// Lookups on [`Node`] by local name, whatever the namespace.
pub trait NodeExt {
    /// The first child named `local`.
    fn kid(&self, local: &str) -> Option<&Node>;
    /// Every child named `local`, in document order.
    fn kids<'a>(&'a self, local: &'a str) -> Box<dyn Iterator<Item = &'a Node> + 'a>;
    /// The trimmed text of the first child named `local`, when not empty.
    fn kid_text(&self, local: &str) -> Option<&str>;
    /// That text as a number.
    fn kid_u32(&self, local: &str) -> Option<u32>;
    /// That text as a decimal number.
    fn kid_f64(&self, local: &str) -> Option<f64>;
    /// That text as a boolean.
    fn kid_bool(&self, local: &str) -> Option<bool>;
    /// The value of the attribute named `local`, whatever its namespace.
    fn attr_any(&self, local: &str) -> Option<&str>;
    /// A path of local names, each the first child of the one before.
    fn path(&self, path: &[&str]) -> Option<&Node>;
}

impl NodeExt for Node {
    fn kid(&self, local: &str) -> Option<&Node> {
        self.children.iter().find(|c| c.name.local == local)
    }

    fn kids<'a>(&'a self, local: &'a str) -> Box<dyn Iterator<Item = &'a Node> + 'a> {
        Box::new(self.children.iter().filter(move |c| c.name.local == local))
    }

    fn kid_text(&self, local: &str) -> Option<&str> {
        self.kid(local).map(Node::text_of).filter(|t| !t.is_empty())
    }

    fn kid_u32(&self, local: &str) -> Option<u32> {
        self.kid_text(local).and_then(parse_u32)
    }

    fn kid_f64(&self, local: &str) -> Option<f64> {
        self.kid_text(local).and_then(parse_f64)
    }

    fn kid_bool(&self, local: &str) -> Option<bool> {
        self.kid_text(local).and_then(parse_bool)
    }

    fn attr_any(&self, local: &str) -> Option<&str> {
        self.attrs.iter().find(|(q, _)| q.local == local).map(|(_, v)| v.as_str())
    }

    fn path(&self, path: &[&str]) -> Option<&Node> {
        let mut cur = self;
        for local in path {
            cur = cur.kid(local)?;
        }
        Some(cur)
    }
}

/// `value` as an attribute-or-element number: the attribute first, then the
/// child element (`Resolution` is written both ways by cameras).
pub fn attr_or_kid_u32(node: &Node, local: &str) -> Option<u32> {
    node.attr_any(local).and_then(parse_u32).or_else(|| node.kid_u32(local))
}

#[cfg(test)]
#[path = "value_tests.rs"]
mod tests;
