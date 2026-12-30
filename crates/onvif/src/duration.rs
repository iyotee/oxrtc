//! `xs:duration` as ONVIF writes it (`PT5S`, `PT1M`, `P0DT0H1M0S`), the one
//! reader and writer of this workspace (F18 OVA5): PTZ timeouts, the pull
//! point's `Timeout` and `InitialTerminationTime`, and the lifetime of a
//! stream address a camera answers with.

use std::time::Duration;

/// The longest duration taken at its word: a camera that writes a century
/// means "does not expire", and a `Duration` of that size only gets added to
/// an `Instant`.
pub const MAX: Duration = Duration::from_secs(30 * 24 * 3600);

/// The longest text read.
const MAX_TEXT: usize = 64;

const DATE: [(char, f64); 4] = [('Y', 31_536_000.0), ('M', 2_592_000.0), ('W', 604_800.0), ('D', 86_400.0)];
const TIME: [(char, f64); 3] = [('H', 3600.0), ('M', 60.0), ('S', 1.0)];

/// The sum of the `<number><unit>` terms of `part`.
fn sum(part: &str, units: &[(char, f64)]) -> Option<f64> {
    let mut total = 0.0;
    let mut number = String::new();
    for c in part.chars() {
        if c.is_ascii_digit() || c == '.' {
            number.push(c);
            continue;
        }
        let factor = units.iter().find(|(u, _)| *u == c)?.1;
        total += number.parse::<f64>().ok()? * factor;
        number.clear();
    }
    number.is_empty().then_some(total)
}

/// Reads an `xs:duration`, capped at [`MAX`]. `None` when the text is not
/// one, when it is negative or when it names no term (`P`, `PT`).
pub fn parse(text: &str) -> Option<Duration> {
    let text = text.trim();
    if text.len() > MAX_TEXT {
        return None;
    }
    let rest = text.strip_prefix('P')?;
    let (date, time) = rest.split_once('T').map_or((rest, ""), |(d, t)| (d, t));
    if date.is_empty() && time.is_empty() {
        return None;
    }
    let seconds = sum(date, &DATE)? + sum(time, &TIME)?;
    if !seconds.is_finite() {
        return Some(MAX);
    }
    Some(Duration::try_from_secs_f64(seconds).unwrap_or(MAX).min(MAX))
}

/// Writes `d` as `PT<seconds>S`, with the milliseconds when it has any.
pub fn format(d: Duration) -> String {
    let d = d.min(MAX);
    match d.subsec_millis() {
        0 => format!("PT{}S", d.as_secs()),
        ms => format!("PT{}.{ms:03}S", d.as_secs()),
    }
}

#[cfg(test)]
#[path = "duration_tests.rs"]
mod tests;
