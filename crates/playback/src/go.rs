//! The few ways of Go's standard library that show on MediaMTX 1.21.3's
//! wire, each measured on the binary: how its `time` package quotes a value in
//! an error, how its JSON writes a string and a number, and how its `url`
//! package reads and writes a query.

use std::fmt::Write as _;

/// A value as Go's `time` package quotes it in an error: `"` and `\` behind a
/// `\`, every byte that is not printable ASCII as `\xhh`.
pub fn quote(value: &[u8]) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for &byte in value {
        match byte {
            b'"' | b'\\' => {
                out.push('\\');
                out.push(char::from(byte));
            }
            0x20..=0x7f => out.push(char::from(byte)),
            // Writing to a string does not fail.
            _ => {
                let _ = write!(out, "\\x{byte:02x}");
            }
        }
    }
    out.push('"');
    out
}

/// Appends `value` as a JSON string, escaped as `encoding/json` does: `<`,
/// `>`, `&`, U+2028 and U+2029 included.
pub fn json_string(value: &str, out: &mut String) {
    out.push('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0'..='\u{1f}' | '<' | '>' | '&' | '\u{2028}' | '\u{2029}' => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// A finite number as `encoding/json` writes it: the shortest digits that
/// read back, no `.0`, an exponent only below `1e-6` or from `1e21` on.
pub fn json_number(value: f64) -> String {
    let magnitude = value.abs();
    if !value.is_finite() {
        return "0".to_owned();
    }
    if magnitude != 0.0 && !(1e-6..1e21).contains(&magnitude) {
        let text = format!("{value:e}");
        // Go writes `1e+21` and `1e-7`.
        return match text.split_once('e') {
            Some((digits, exponent)) if !exponent.starts_with('-') => format!("{digits}e+{exponent}"),
            _ => text,
        };
    }
    format!("{value}")
}

/// A value of a query as `url.QueryEscape` writes it: a space as `+`,
/// everything but letters, digits and `- _ . ~` as `%HH`.
pub fn query_escape(value: &str, out: &mut String) {
    for byte in value.bytes() {
        match byte {
            b' ' => out.push('+'),
            b'-' | b'_' | b'.' | b'~' => out.push(char::from(byte)),
            byte if byte.is_ascii_alphanumeric() => out.push(char::from(byte)),
            byte => {
                let _ = write!(out, "%{byte:02X}");
            }
        }
    }
}

/// One `key=value` of a query, as the bytes it decodes to.
pub type Pair = (Vec<u8>, Vec<u8>);

/// Reads a query as Go's `url.ParseQuery` does, in order: `+` is a space and
/// `%HH` its byte; a pair with a `;` or a `%` that is not followed by two hex
/// digits is left out. At most `max` pairs: `None` for more.
pub fn parse_query(query: &str, max: usize) -> Option<Vec<Pair>> {
    let mut pairs = Vec::new();
    for pair in query.split('&').filter(|pair| !pair.is_empty() && !pair.contains(';')) {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        let (Some(key), Some(value)) = (unescape(key), unescape(value)) else { continue };
        if pairs.len() >= max {
            return None;
        }
        pairs.push((key, value));
    }
    Some(pairs)
}

fn unescape(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len());
    let mut bytes = text.bytes();
    while let Some(byte) = bytes.next() {
        match byte {
            b'+' => out.push(b' '),
            b'%' => {
                let high = char::from(bytes.next()?).to_digit(16)?;
                let low = char::from(bytes.next()?).to_digit(16)?;
                out.push(u8::try_from(high * 16 + low).ok()?);
            }
            byte => out.push(byte),
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn json(value: &str) -> String {
        let mut out = String::new();
        json_string(value, &mut out);
        out
    }

    #[test]
    fn strings_are_escaped_as_encoding_json_does() {
        // Measured: `path=%3Cx%3E%26` in MediaMTX's error body.
        let escaped: String = ["003c", "x", "003e", "0026"]
            .iter()
            .map(|part| if part.len() == 4 { format!("\\u{part}") } else { (*part).to_owned() })
            .collect();
        assert_eq!(json("<x>&"), format!("\"{escaped}\""));
        assert_eq!(json("a\"b\\c\n\r\t\u{8}\u{c}\0\u{1f}"), r#""a\"b\\c\n\r\t\b\f\u0000\u001f""#);
        assert_eq!(json("\u{2028}\u{2029}é\u{fffd}"), "\"\\u2028\\u2029é\u{fffd}\"");
    }

    #[test]
    fn numbers_are_written_as_encoding_json_does() {
        for (value, written) in [
            (10.095_666, "10.095666"),
            (4.7, "4.7"),
            (10.0, "10"),
            (0.0, "0"),
            (-1.5, "-1.5"),
            (1e-6, "0.000001"),
            (1e-7, "1e-7"),
            (1.5e21, "1.5e+21"),
            (f64::NAN, "0"),
        ] {
            assert_eq!(json_number(value), written);
        }
    }

    #[test]
    fn a_query_is_written_as_url_values_encode_does() {
        let mut out = String::new();
        query_escape("2026-12-01T12:23:52.298065+01:00 a_b~c/", &mut out);
        assert_eq!(out, "2026-12-01T12%3A23%3A52.298065%2B01%3A00+a_b~c%2F");
    }

    #[test]
    fn a_query_is_read_as_url_parse_query_does() {
        let pairs = parse_query("a=1+2&b=%41%ff&&c&d;e=1&f=%4&g=%zz&a=3=4", 8).unwrap();
        let pair = |k: &str, v: &[u8]| (k.as_bytes().to_vec(), v.to_vec());
        assert_eq!(pairs, [pair("a", b"1 2"), pair("b", b"A\xff"), pair("c", b""), pair("a", b"3=4")]);
        assert_eq!(parse_query("a&b&c", 2), None);
        assert_eq!(parse_query("", 0), Some(Vec::new()));
    }
}
