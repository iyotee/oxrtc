//! What an answer means, and how long to wait before the next attempt.
//!
//! Success is a 2xx. A redirect is a failed delivery that is not retried
//! (it is never followed: the receiver moved, an operator must say where). 408,
//! 425, 429, every 5xx, a connect error, a reset, a TLS failure and a timeout
//! are retried; any other 4xx is final.

use std::time::Duration;

use crate::transport::{HookReply, TransportError};

/// The first wait, before jitter.
pub const BASE_BACKOFF_MS: u64 = 500;

/// Why a delivery did not succeed. A class and never a text: the delivery
/// log shows it, and it cannot carry a URL.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Failure {
    /// A status the receiver answered.
    Status(u16),
    /// The connection could not be made.
    Connect,
    /// The TLS handshake failed.
    Tls,
    /// The deadline passed.
    Timeout,
    /// The connection ended before the answer.
    Reset,
    /// The answer is not HTTP.
    Protocol,
    /// The request could not be built.
    Invalid,
}

impl Failure {
    /// The name the stats and the log use.
    #[must_use]
    pub fn name(self) -> String {
        match self {
            Self::Status(code) => format!("status_{code}"),
            Self::Connect => "connect".to_owned(),
            Self::Tls => "tls".to_owned(),
            Self::Timeout => "timeout".to_owned(),
            Self::Reset => "reset".to_owned(),
            Self::Protocol => "protocol".to_owned(),
            Self::Invalid => "invalid".to_owned(),
        }
    }
}

/// What the engine does with an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// A 2xx.
    Delivered,
    /// Try again, no sooner than `hint` when the receiver said so.
    Retry {
        /// Why this attempt failed.
        why: Failure,
        /// The receiver's `Retry-After`.
        hint: Option<Duration>,
    },
    /// Never try again.
    Final(Failure),
}

/// Reads an answer. `now_secs` is Unix seconds, for a `Retry-After` date.
#[must_use]
pub fn classify(result: &Result<HookReply, TransportError>, now_secs: u64) -> Verdict {
    match result {
        Ok(reply) => match reply.status {
            200..=299 => Verdict::Delivered,
            code @ (408 | 425 | 429 | 500..=599) => Verdict::Retry {
                why: Failure::Status(code),
                hint: reply.retry_after.as_deref().and_then(|v| parse_retry_after(v, now_secs)),
            },
            code => Verdict::Final(Failure::Status(code)),
        },
        Err(TransportError::Connect) => Verdict::Retry { why: Failure::Connect, hint: None },
        Err(TransportError::Tls(_)) => Verdict::Retry { why: Failure::Tls, hint: None },
        Err(TransportError::Timeout) => Verdict::Retry { why: Failure::Timeout, hint: None },
        Err(TransportError::Reset) => Verdict::Retry { why: Failure::Reset, hint: None },
        Err(TransportError::Protocol) => Verdict::Retry { why: Failure::Protocol, hint: None },
        Err(TransportError::Invalid(_)) => Verdict::Final(Failure::Invalid),
    }
}

/// The wait after the `failed`th failure (from 1): 0.5 s, 1 s, 2 s, 4 s...
/// capped at `max_ms`, each plus or minus 25 % by `unit` (a number in [0, 1):
/// the caller's random source, so a test picks it).
#[must_use]
pub fn backoff(failed: u32, max_ms: u32, unit: f64) -> Duration {
    let max = u64::from(max_ms);
    let exponent = failed.saturating_sub(1).min(30);
    let base = BASE_BACKOFF_MS.saturating_mul(1u64 << exponent).min(max);
    let factor = 0.75 + 0.5 * unit.clamp(0.0, 1.0);
    // The product is below 2^53 and positive: the cast neither wraps nor loses a unit.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, clippy::cast_precision_loss)]
    let jittered = (base as f64 * factor).round() as u64;
    Duration::from_millis(jittered.min(max))
}

/// `Retry-After`: a number of seconds, or an HTTP date (IMF-fixdate,
/// `Sun, 06 Nov 1994 08:49:37 GMT`), then the time left until it.
#[must_use]
pub fn parse_retry_after(text: &str, now_secs: u64) -> Option<Duration> {
    let text = text.trim();
    if !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) {
        return text.parse::<u64>().ok().map(Duration::from_secs);
    }
    let at = parse_http_date(text)?;
    Some(Duration::from_secs(at.saturating_sub(now_secs)))
}

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// Unix seconds of an IMF-fixdate.
fn parse_http_date(text: &str) -> Option<u64> {
    let (_, rest) = text.split_once(", ")?;
    let mut words = rest.split(' ');
    let day: u64 = words.next()?.parse().ok()?;
    let month_name = words.next()?;
    let month = u64::try_from(MONTHS.iter().position(|m| *m == month_name)?).ok()? + 1;
    let year: u64 = words.next()?.parse().ok()?;
    let mut clock = words.next()?.split(':');
    let (h, m, s): (u64, u64, u64) =
        (clock.next()?.parse().ok()?, clock.next()?.parse().ok()?, clock.next()?.parse().ok()?);
    if words.next()? != "GMT" || words.next().is_some() || !(1..=31).contains(&day) || h > 23 || m > 59 || s > 60 {
        return None;
    }
    if !(1970..=9999).contains(&year) {
        return None;
    }
    Some(days_from_civil(year, month, day) * 86_400 + h * 3600 + m * 60 + s)
}

/// Days from 1970-01-01 (Howard Hinnant's `days_from_civil`), `year >= 1970`.
fn days_from_civil(year: u64, month: u64, day: u64) -> u64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y / 400;
    let year_of_era = y % 400;
    let shifted = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * shifted + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    (era * 146_097 + day_of_era).saturating_sub(719_468)
}

#[cfg(test)]
#[path = "retry_tests.rs"]
mod tests;
