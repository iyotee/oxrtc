//! Lines, numbers and hexadecimal strings as playlists write them.

/// Whitespace a playlist line may be padded with.
fn is_pad(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\x0b' | '\x0c')
}

/// The line without its padding.
pub(crate) fn trim(line: &str) -> &str {
    line.trim_matches(is_pad)
}

/// The lines of a text split on LF, CRLF or a lone CR (some encoders write
/// each), as `(number from 1, trimmed text)`. A text that ends with a line
/// break has no empty last line.
pub(crate) struct Lines<'a> {
    rest: &'a str,
    number: usize,
}

impl<'a> Lines<'a> {
    pub(crate) const fn new(text: &'a str) -> Self {
        Self { rest: text, number: 0 }
    }
}

impl<'a> Iterator for Lines<'a> {
    type Item = (usize, &'a str);

    fn next(&mut self) -> Option<Self::Item> {
        if self.rest.is_empty() {
            return None;
        }
        self.number += 1;
        let Some(at) = self.rest.find(['\r', '\n']) else {
            let line = self.rest;
            self.rest = "";
            return Some((self.number, trim(line)));
        };
        let (line, tail) = self.rest.split_at_checked(at)?;
        self.rest = tail.strip_prefix("\r\n").or_else(|| tail.get(1..)).unwrap_or("");
        Some((self.number, trim(line)))
    }
}

/// `value` cut to at most `max` bytes, on a character boundary.
pub(crate) fn cut(value: &str, max: usize) -> String {
    let mut end = value.len().min(max);
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    value.get(..end).unwrap_or("").to_owned()
}

/// An unsigned decimal integer: digits only (no sign, no space).
pub(crate) fn uint(text: &str) -> Option<u64> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

/// A decimal number of seconds (`10`, `10.0`, `.5`, `9.97667`) as whole
/// microseconds, rounded half up. No exponent, no sign.
pub(crate) fn decimal_micros(text: &str) -> Option<u64> {
    let (whole, frac) = text.split_once('.').unwrap_or((text, ""));
    if whole.is_empty() && frac.is_empty() {
        return None;
    }
    if !whole.bytes().all(|b| b.is_ascii_digit()) || !frac.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let whole = if whole.is_empty() { 0 } else { whole.parse::<u64>().ok()? };
    let mut micros: u64 = 0;
    let mut digits = frac.bytes();
    for _ in 0..6 {
        micros = micros * 10 + digits.next().map_or(0, |b| u64::from(b - b'0'));
    }
    if digits.next().is_some_and(|b| b >= b'5') {
        micros += 1;
    }
    whole.checked_mul(1_000_000)?.checked_add(micros)
}

/// A signed decimal number of seconds as microseconds.
pub(crate) fn signed_micros(text: &str) -> Option<i64> {
    let (negative, digits) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    let micros = i64::try_from(decimal_micros(digits)?).ok()?;
    Some(if negative { -micros } else { micros })
}

/// `0x` followed by hexadecimal digits, as bytes (an odd count is padded with
/// a leading zero).
pub(crate) fn hex_bytes(text: &str) -> Option<Vec<u8>> {
    let digits = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X"))?;
    if digits.is_empty() || digits.len() > 4096 {
        return None;
    }
    let mut out = Vec::with_capacity(digits.len() / 2 + 1);
    let mut pending = if digits.len() % 2 == 1 { Some(0) } else { None };
    for digit in digits.chars().map(|c| c.to_digit(16)) {
        let digit = digit?;
        match pending.take() {
            Some(high) => out.push(u8::try_from(high * 16 + digit).ok()?),
            None => pending = Some(digit),
        }
    }
    Some(out)
}

/// `WIDTHxHEIGHT`.
pub(crate) fn resolution(text: &str) -> Option<(u32, u32)> {
    let (w, h) = text.split_once(['x', 'X'])?;
    Some((u32::try_from(uint(w)?).ok()?, u32::try_from(uint(h)?).ok()?))
}

/// Lowercase hexadecimal with the `0x` prefix, zero-padded to `len` bytes.
pub(crate) fn hex_text(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(2 + bytes.len() * 2);
    out.push_str("0x");
    for b in bytes {
        out.push_str(&format!("{b:02X}"));
    }
    out
}
