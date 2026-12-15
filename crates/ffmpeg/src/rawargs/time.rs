//! Times and numbers of inline arguments, read strictly: a value is a number
//! of the shape FFmpeg documents or it is refused, so no token that reaches
//! FFmpeg is anything but digits, dots, colons and the unit letters.

/// Longest time, in seconds: 99 hours.
pub(super) const MAX_SECONDS: f64 = 356_400.0;

/// `-ss`, `-t`, `-to`: seconds (`90`, `1.5`) or `[HH:]MM:SS[.ms]`
/// (`00:00:20`, `1:30`, `00:01:30.250`), at most 99 hours.
pub(super) fn time(value: &str) -> Result<(), &'static str> {
    if value.len() > 16 {
        return Err("a time is at most 16 characters");
    }
    let parts: Vec<&str> = value.split(':').collect();
    if parts.len() > 3 {
        return Err("a time is seconds or [HH:]MM:SS[.ms]");
    }
    let mut seconds = 0.0_f64;
    for (index, part) in parts.iter().enumerate() {
        let last = index + 1 == parts.len();
        let (whole, fraction) = match part.split_once('.') {
            Some((w, f)) if last => (w, Some(f)),
            Some(_) => return Err("only the seconds have a fraction"),
            None => (*part, None),
        };
        if whole.is_empty() || whole.len() > 6 || !whole.bytes().all(|b| b.is_ascii_digit()) {
            return Err("a time is seconds or [HH:]MM:SS[.ms]");
        }
        if let Some(f) = fraction
            && (f.is_empty() || f.len() > 6 || !f.bytes().all(|b| b.is_ascii_digit()))
        {
            return Err("a time is seconds or [HH:]MM:SS[.ms]");
        }
        let value: f64 = part.parse().map_err(|_| "a time is seconds or [HH:]MM:SS[.ms]")?;
        if parts.len() > 1 && !last && value >= 60.0 && index > 0 {
            return Err("minutes and seconds are under 60");
        }
        if parts.len() > 1 && index > 0 && last && value >= 60.0 {
            return Err("minutes and seconds are under 60");
        }
        seconds = seconds * 60.0 + value;
    }
    if seconds > MAX_SECONDS {
        return Err("a time is at most 99 hours");
    }
    Ok(())
}

/// A whole number written in decimal (`-1` only where `min` is negative).
pub(super) fn int(value: &str, min: i64, max: i64) -> Result<i64, &'static str> {
    let digits = value.strip_prefix('-').unwrap_or(value);
    if digits.is_empty() || digits.len() > 11 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err("expected a whole number");
    }
    if value.starts_with('-') && min >= 0 {
        return Err("a negative number is not accepted here");
    }
    let n: i64 = value.parse().map_err(|_| "expected a whole number")?;
    if n < min || n > max {
        return Err("outside the accepted range");
    }
    Ok(n)
}

/// A decimal number (`0.5`, `23`), no exponent, no sign unless `min` is negative.
pub(super) fn float(value: &str, min: f64, max: f64) -> Result<f64, &'static str> {
    let digits = value.strip_prefix('-').unwrap_or(value);
    let shaped = match digits.split_once('.') {
        Some((w, f)) => {
            !w.is_empty() && w.len() <= 8 && f.len() <= 8 && !f.is_empty() && [w, f].iter().all(|p| all_digits(p))
        }
        None => !digits.is_empty() && digits.len() <= 8 && all_digits(digits),
    };
    if !shaped {
        return Err("expected a decimal number");
    }
    if value.starts_with('-') && min >= 0.0 {
        return Err("a negative number is not accepted here");
    }
    let n: f64 = value.parse().map_err(|_| "expected a decimal number")?;
    if n < min || n > max {
        return Err("outside the accepted range");
    }
    Ok(n)
}

fn all_digits(text: &str) -> bool {
    text.bytes().all(|b| b.is_ascii_digit())
}

/// A frame rate: a whole number, a decimal or a fraction (`25`, `29.97`,
/// `30000/1001`), between 1/10 and 1000 frames a second.
pub(super) fn rate(value: &str) -> Result<(), &'static str> {
    if let Some((n, d)) = value.split_once('/') {
        let n = int(n, 1, 1_000_000)?;
        let d = int(d, 1, 1_000_000)?;
        let rate = n as f64 / d as f64;
        return if (0.1..=1000.0).contains(&rate) { Ok(()) } else { Err("outside the accepted range") };
    }
    float(value, 0.1, 1000.0).map(|_| ())
}

/// `-s`, `-video_size`: `WxH`, each side 16 to 16384.
pub(super) fn size(value: &str) -> Result<(), &'static str> {
    let (w, h) = value.split_once('x').ok_or("expected WIDTHxHEIGHT")?;
    int(w, 16, 16384)?;
    int(h, 16, 16384)?;
    Ok(())
}

/// `-b:v`, `-maxrate`: a whole number, then nothing or `k` or `M`
/// (`2000k`, `1M`, `128000`), 1 bit to 1 Gbit a second.
pub(super) fn bitrate(value: &str) -> Result<(), &'static str> {
    let (digits, factor) = match value.as_bytes().last() {
        Some(b'k' | b'K') => (&value[..value.len() - 1], 1_000_i64),
        Some(b'M') => (&value[..value.len() - 1], 1_000_000),
        _ => (value, 1),
    };
    let n = int(digits, 1, 1_000_000_000)?;
    if n.saturating_mul(factor) > 1_000_000_000 {
        return Err("outside the accepted range");
    }
    Ok(())
}
