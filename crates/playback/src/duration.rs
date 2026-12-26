//! A duration as MediaMTX 1.21.3's `duration` reads it: seconds as a number
//! (`strconv.ParseFloat`), else a Go duration (`1h30m`, `time.ParseDuration`,
//! whose words the error has). Nanoseconds, which may be negative.
//!
//! [`go_duration`] is also how `frame.jpeg`'s `cache` is read, go2rtc's.

use crate::go;

/// `1 << 63`: the largest magnitude a Go duration holds.
const LIMIT: u64 = 1 << 63;

/// MediaMTX's `duration`: a number of seconds, else a Go duration.
///
/// A number past what nanoseconds hold is the longest (or shortest) one, and
/// "not a number" the shortest: nothing is played for it.
pub fn seconds_or_go(text: &[u8]) -> Result<i64, String> {
    match std::str::from_utf8(text).ok().and_then(float) {
        Some(seconds) if seconds.is_nan() => Ok(i64::MIN),
        // `as` saturates at both ends.
        Some(seconds) => Ok((seconds * 1e9) as i64),
        None => go_duration(text),
    }
}

/// `strconv.ParseFloat`: `None` for what is not a number, or too large for
/// one (an error in Go, infinity in Rust).
fn float(text: &str) -> Option<f64> {
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    if let Some(hex) = unsigned.strip_prefix("0x").or_else(|| unsigned.strip_prefix("0X")) {
        let value = hex_float(hex)?;
        return Some(if text.starts_with('-') { -value } else { value });
    }
    let value: f64 = text.parse().ok()?;
    let spelled = unsigned.eq_ignore_ascii_case("inf") || unsigned.eq_ignore_ascii_case("infinity");
    (!value.is_infinite() || spelled).then_some(value)
}

/// `1.8p1`: hex digits and a power of two, which Go takes.
fn hex_float(text: &str) -> Option<f64> {
    let (mantissa, exponent) = text.split_once(['p', 'P'])?;
    let exponent: i32 = exponent.parse().ok()?;
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    if whole.is_empty() && fraction.is_empty() {
        return None;
    }
    let mut value = 0.0_f64;
    for c in whole.chars() {
        value = value * 16.0 + f64::from(c.to_digit(16)?);
    }
    let mut scale = 1.0 / 16.0;
    for c in fraction.chars() {
        value += f64::from(c.to_digit(16)?) * scale;
        scale /= 16.0;
    }
    let value = value * 2.0_f64.powi(exponent);
    value.is_finite().then_some(value)
}

/// `time.ParseDuration`: `[-+]?` then numbers each with a unit (`ns`, `us`,
/// `µs`, `ms`, `s`, `m`, `h`), or `0` alone. The error is Go's.
pub fn go_duration(text: &[u8]) -> Result<i64, String> {
    let invalid = || format!("time: invalid duration {}", go::quote(text));
    let (negative, mut rest) = match text.split_first() {
        Some((b'-', rest)) => (true, rest),
        Some((b'+', rest)) => (false, rest),
        _ => (false, text),
    };
    if rest == b"0" {
        return Ok(0);
    }
    if rest.is_empty() {
        return Err(invalid());
    }
    let mut total = 0_u64;
    while !rest.is_empty() {
        if !rest.first().is_some_and(|b| *b == b'.' || b.is_ascii_digit()) {
            return Err(invalid());
        }
        let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
        let (whole_digits, after) = rest.split_at(digits);
        let mut whole = 0_u64;
        for b in whole_digits {
            whole = whole
                .checked_mul(10)
                .and_then(|w| w.checked_add(u64::from(b - b'0')))
                .filter(|w| *w <= LIMIT)
                .ok_or_else(invalid)?;
        }
        rest = after;
        let (mut fraction, mut scale, mut fraction_digits) = (0_u64, 1.0_f64, 0);
        if let Some(after) = rest.strip_prefix(b".") {
            fraction_digits = after.iter().take_while(|b| b.is_ascii_digit()).count();
            let mut full = false;
            for b in after.iter().take(fraction_digits) {
                // Digits past what fits are left out, as Go does.
                match fraction.checked_mul(10).and_then(|f| f.checked_add(u64::from(b - b'0'))) {
                    Some(next) if !full && next <= LIMIT => {
                        fraction = next;
                        scale *= 10.0;
                    }
                    _ => full = true,
                }
            }
            rest = after.get(fraction_digits..).unwrap_or_default();
        }
        if digits == 0 && fraction_digits == 0 {
            return Err(invalid());
        }
        let length = rest.iter().take_while(|b| **b != b'.' && !b.is_ascii_digit()).count();
        if length == 0 {
            return Err(format!("time: missing unit in duration {}", go::quote(text)));
        }
        let (name, after) = rest.split_at(length);
        rest = after;
        let unit = unit(name)
            .ok_or_else(|| format!("time: unknown unit {} in duration {}", go::quote(name), go::quote(text)))?;
        let mut value = whole.checked_mul(unit).filter(|v| *v <= LIMIT).ok_or_else(invalid)?;
        if fraction > 0 {
            value = value
                .checked_add((fraction as f64 * (unit as f64 / scale)) as u64)
                .filter(|v| *v <= LIMIT)
                .ok_or_else(invalid)?;
        }
        total = total.checked_add(value).filter(|t| *t <= LIMIT).ok_or_else(invalid)?;
    }
    if negative {
        // `-(1 << 63)` is the one magnitude only a negative duration holds.
        return Ok(0_i64.saturating_sub_unsigned(total));
    }
    i64::try_from(total).map_err(|_| invalid())
}

/// A unit's nanoseconds.
fn unit(name: &[u8]) -> Option<u64> {
    Some(match std::str::from_utf8(name).ok()? {
        "ns" => 1,
        "us" | "\u{b5}s" | "\u{3bc}s" => 1_000,
        "ms" => 1_000_000,
        "s" => 1_000_000_000,
        "m" => 60_000_000_000,
        "h" => 3_600_000_000_000,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: i64 = 1_000_000_000;

    #[test]
    fn seconds_and_go_durations() {
        for (text, nanos) in [
            ("1", S),
            ("10.095666", 10_095_666_000),
            ("-5", -5 * S),
            ("1e3", 1000 * S),
            ("0x1p4", 16 * S),
            ("-0x1.8p1", -3 * S),
            ("inf", i64::MAX),
            ("+Infinity", i64::MAX),
            ("1e30", i64::MAX),
            ("-inf", i64::MIN),
            ("nan", i64::MIN),
            ("0", 0),
            ("1.5s", 3 * S / 2),
            (".5s", S / 2),
            ("5.s", 5 * S),
            ("1h30m", 5400 * S),
            ("2m3.5s", 123 * S + S / 2),
            ("250\u{b5}s", 250_000),
            ("250\u{3bc}s", 250_000),
            ("-2h", -7200 * S),
            ("+0", 0),
            ("9223372036854775807ns", i64::MAX),
            ("-9223372036854775808ns", i64::MIN),
            ("0.100000000000000000000h", 360 * S),
        ] {
            assert_eq!(seconds_or_go(text.as_bytes()), Ok(nanos), "{text}");
        }
    }

    #[test]
    fn errors_are_gos() {
        for (text, said) in [
            ("", r#"time: invalid duration """#),
            ("abc", r#"time: invalid duration "abc""#),
            ("-", r#"time: invalid duration "-""#),
            (".", r#"time: invalid duration ".""#),
            ("1e400", r#"time: unknown unit "e" in duration "1e400""#),
            ("5x", r#"time: unknown unit "x" in duration "5x""#),
            ("1_0", r#"time: unknown unit "_" in duration "1_0""#),
            ("0x10", r#"time: unknown unit "x" in duration "0x10""#),
            ("1h30", r#"time: missing unit in duration "1h30""#),
            ("999999999999999999999h", r#"time: invalid duration "999999999999999999999h""#),
            ("9223372036854775808ns", r#"time: invalid duration "9223372036854775808ns""#),
            ("1 s", r#"time: unknown unit " s" in duration "1 s""#),
            ("\u{b5}s", r#"time: invalid duration "\xc2\xb5s""#),
        ] {
            assert_eq!(seconds_or_go(text.as_bytes()), Err(said.to_owned()), "{text:?}");
        }
    }
}
