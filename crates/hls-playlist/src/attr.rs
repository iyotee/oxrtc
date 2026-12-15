//! The attribute list: `NAME=value,NAME="quoted, with commas",...`. One parser
//! for every tag that carries one, bounded.

use crate::text;

/// One `NAME=value`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Attr<'a> {
    /// The name as written.
    pub name: &'a str,
    /// The value, without its quotes.
    pub value: &'a str,
    /// Whether the value was a quoted string.
    pub quoted: bool,
}

impl Attr<'_> {
    /// A decimal integer.
    pub fn as_u64(&self) -> Option<u64> {
        text::uint(self.value)
    }

    /// A decimal number with a fraction, as whole thousandths (frame rates).
    pub fn as_milli(&self) -> Option<u64> {
        text::decimal_micros(self.value).map(|micros| micros / 1000)
    }

    /// A decimal number of seconds, as microseconds.
    pub fn as_micros(&self) -> Option<u64> {
        text::decimal_micros(self.value)
    }

    /// `0x...` as bytes.
    pub fn as_hex(&self) -> Option<Vec<u8>> {
        text::hex_bytes(self.value)
    }

    /// `WxH`.
    pub fn as_resolution(&self) -> Option<(u32, u32)> {
        text::resolution(self.value)
    }

    /// `YES`.
    pub fn is_yes(&self) -> bool {
        self.value.eq_ignore_ascii_case("YES")
    }
}

/// Why an attribute list cannot be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttrError {
    /// A quoted string never closed.
    Unterminated,
    /// More attributes than the limit.
    TooMany,
}

impl AttrError {
    /// The reason as a fixed text.
    pub const fn reason(self) -> &'static str {
        match self {
            Self::Unterminated => "a quoted attribute is not closed",
            Self::TooMany => "too many attributes in one tag",
        }
    }
}

/// The attributes of one tag, in the order written.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Attrs<'a> {
    items: Vec<Attr<'a>>,
}

impl<'a> Attrs<'a> {
    /// Reads at most `max` attributes. A token without `=` is skipped;
    /// anything between a closing quote and the next comma is ignored.
    pub fn parse(text: &'a str, max: usize) -> Result<Self, AttrError> {
        let mut items = Vec::new();
        let mut rest = text;
        loop {
            rest = rest.trim_start_matches([' ', '\t', ',']);
            if rest.is_empty() {
                break;
            }
            let end = rest.find(['=', ',']).unwrap_or(rest.len());
            let (name, tail) = rest.split_at_checked(end).unwrap_or((rest, ""));
            let Some(after_eq) = tail.strip_prefix('=') else {
                // A token without a value: skipped.
                rest = tail;
                continue;
            };
            let (value, quoted, remainder) = if let Some(quoted) = after_eq.strip_prefix('"') {
                let close = quoted.find('"').ok_or(AttrError::Unterminated)?;
                let (value, after) = quoted.split_at_checked(close).ok_or(AttrError::Unterminated)?;
                let after = after.get(1..).unwrap_or("");
                // Whatever follows the closing quote up to the comma is ignored.
                let skip = after.find(',').unwrap_or(after.len());
                (value, true, after.get(skip..).unwrap_or(""))
            } else {
                let stop = after_eq.find(',').unwrap_or(after_eq.len());
                let (value, remainder) = after_eq.split_at_checked(stop).unwrap_or((after_eq, ""));
                (text::trim(value), false, remainder)
            };
            let name = text::trim(name);
            // A bare value with a quote inside is neither a name nor a string: skipped.
            if !name.is_empty() && (quoted || !value.contains('"')) {
                if items.len() >= max {
                    return Err(AttrError::TooMany);
                }
                items.push(Attr { name, value, quoted });
            }
            rest = remainder;
        }
        Ok(Self { items })
    }

    /// The first attribute of this name (case-insensitive).
    pub fn get(&self, name: &str) -> Option<&Attr<'a>> {
        self.items.iter().find(|a| a.name.eq_ignore_ascii_case(name))
    }

    /// The text value of the first attribute of this name.
    pub fn str(&self, name: &str) -> Option<&'a str> {
        self.get(name).map(|a| a.value)
    }

    /// The decimal value of the first attribute of this name.
    pub fn u64(&self, name: &str) -> Option<u64> {
        self.get(name).and_then(Attr::as_u64)
    }

    /// Whether the attribute is present and `YES`.
    pub fn yes(&self, name: &str) -> bool {
        self.get(name).is_some_and(Attr::is_yes)
    }

    /// Every attribute in order.
    pub fn iter(&self) -> std::slice::Iter<'_, Attr<'a>> {
        self.items.iter()
    }

    /// How many attributes were read.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Whether none were.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

impl<'s, 'a> IntoIterator for &'s Attrs<'a> {
    type Item = &'s Attr<'a>;
    type IntoIter = std::slice::Iter<'s, Attr<'a>>;

    fn into_iter(self) -> Self::IntoIter {
        self.items.iter()
    }
}
