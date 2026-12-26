//! Wall times as MediaMTX 1.21.3's playback server reads and writes them:
//! RFC 3339, read the way Go's `time.Parse(time.RFC3339, ..)` reads it, with
//! its words when it cannot (a client built for MediaMTX shows them), and
//! written as its `RFC3339Nano` does.
//!
//! Go's reading is looser than RFC 3339 in places, all measured on the
//! reference binary and kept: a one-digit hour, a `,` before the fraction,
//! fraction digits past the ninth dropped, an offset up to `+24:60`.

use std::cmp::Ordering;
use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::go;

/// The layout Go names in its errors.
const LAYOUT: &str = "2006-01-02T15:04:05Z07:00";
/// The largest offset read (`+24:60`), in seconds.
const MAX_OFFSET_S: i32 = (24 * 60 + 60) * 60;
const NANOS: i128 = 1_000_000_000;

/// An instant, and the offset from UTC it is written with.
#[derive(Debug, Clone, Copy)]
pub struct WallTime {
    unix_s: i64,
    nanos: u32,
    offset_s: i32,
}

impl PartialEq for WallTime {
    /// The same instant, whatever it is written with.
    fn eq(&self, other: &Self) -> bool {
        self.unix_nanos() == other.unix_nanos()
    }
}

impl Eq for WallTime {}

impl PartialOrd for WallTime {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for WallTime {
    fn cmp(&self, other: &Self) -> Ordering {
        self.unix_nanos().cmp(&other.unix_nanos())
    }
}

impl WallTime {
    /// `unix_s` seconds and `nanos` after 1970 (UTC), written `offset_s`
    /// seconds east of UTC. `None` for a nanosecond count of a second or
    /// more, or an offset past `24:60`.
    pub fn new(unix_s: i64, nanos: u32, offset_s: i32) -> Option<Self> {
        let valid = nanos < 1_000_000_000 && offset_s.unsigned_abs() <= MAX_OFFSET_S.unsigned_abs();
        valid.then_some(Self { unix_s, nanos, offset_s })
    }

    /// The system's clock, written `offset_s` east of UTC.
    pub fn from_system(time: SystemTime, offset_s: i32) -> Option<Self> {
        let nanos = match time.duration_since(UNIX_EPOCH) {
            Ok(after) => i128::try_from(after.as_nanos()).ok()?,
            Err(before) => -i128::try_from(before.duration().as_nanos()).ok()?,
        };
        Self::from_unix_nanos(nanos, offset_s)
    }

    /// The instant `nanos` after 1970 (UTC).
    pub fn from_unix_nanos(nanos: i128, offset_s: i32) -> Option<Self> {
        let unix_s = i64::try_from(nanos.div_euclid(NANOS)).ok()?;
        let rest = u32::try_from(nanos.rem_euclid(NANOS)).ok()?;
        Self::new(unix_s, rest, offset_s)
    }

    /// Nanoseconds since 1970 (UTC), negative before.
    pub fn unix_nanos(self) -> i128 {
        i128::from(self.unix_s) * NANOS + i128::from(self.nanos)
    }

    /// The offset it is written with, in seconds east of UTC.
    pub fn offset_seconds(self) -> i32 {
        self.offset_s
    }

    /// Reads a time as Go's `time.Parse(time.RFC3339, text)` does; the error
    /// is Go's, the value quoted as it quotes it.
    pub fn parse(text: &[u8]) -> Result<Self, String> {
        let mut at = Cursor { whole: text, rest: text };
        let year = at.year()?;
        at.literal(b'-', "-")?;
        let month = at.fixed("01")?;
        if !(1..=12).contains(&month) {
            return Err(at.range("month"));
        }
        at.literal(b'-', "-")?;
        let day = at.fixed("02")?;
        at.literal(b'T', "T")?;
        let hour = at.hour()?;
        at.literal(b':', ":")?;
        let minute = at.fixed("04")?;
        if minute >= 60 {
            return Err(at.range("minute"));
        }
        at.literal(b':', ":")?;
        let second = at.fixed("05")?;
        if second >= 60 {
            return Err(at.range("second"));
        }
        let nanos = at.fraction();
        let offset_s = at.offset()?;
        if !at.rest.is_empty() {
            return Err(format!("parsing time {}: extra text: {}", go::quote(text), go::quote(at.rest)));
        }
        if day < 1 || day > days_in(year, month) {
            return Err(at.range("day"));
        }
        let days = days_from_civil(i64::from(year), month, day);
        let local = days * 86_400 + i64::from(hour * 3600 + minute * 60 + second);
        Ok(Self { unix_s: local - i64::from(offset_s), nanos, offset_s })
    }
}

impl fmt::Display for WallTime {
    /// Go's `RFC3339Nano`: the fraction without its trailing zeros, left out
    /// when zero, `Z` for UTC.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let local = self.unix_s.saturating_add(i64::from(self.offset_s));
        let (year, month, day) = civil_from_days(local.div_euclid(86_400));
        let second = local.rem_euclid(86_400);
        write!(f, "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}", second / 3600, second / 60 % 60, second % 60)?;
        if self.nanos != 0 {
            let digits = format!("{:09}", self.nanos);
            write!(f, ".{}", digits.trim_end_matches('0'))?;
        }
        if self.offset_s == 0 {
            return f.write_str("Z");
        }
        // Minutes: a part of a minute is dropped, as Go does.
        let minutes = self.offset_s.unsigned_abs() / 60;
        let sign = if self.offset_s < 0 { '-' } else { '+' };
        write!(f, "{sign}{:02}:{:02}", minutes / 60, minutes % 60)
    }
}

/// The proleptic Gregorian date `days` after 1970-01-01 (Howard Hinnant's
/// `civil_from_days`): year, month 1 to 12, day 1 to 31.
pub fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days.saturating_add(719_468);
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 { shifted + 3 } else { shifted - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    // `month` is 1 to 12 and `day` 1 to 31 by construction.
    (year, u32::try_from(month).unwrap_or(1), u32::try_from(day).unwrap_or(1))
}

/// The inverse of [`civil_from_days`], for a year of four digits.
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let shifted = i64::from(if month > 2 { month - 3 } else { month + 9 });
    let day_of_year = (153 * shifted + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn days_in(year: u32, month: u32) -> u32 {
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    match month {
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => 31,
    }
}

/// What is left of the value being read.
struct Cursor<'a> {
    whole: &'a [u8],
    rest: &'a [u8],
}

fn digit(byte: Option<&u8>) -> Option<u32> {
    byte.filter(|b| b.is_ascii_digit()).map(|b| u32::from(b - b'0'))
}

impl Cursor<'_> {
    fn cannot(&self, element: &[u8], layout: &str) -> String {
        format!(
            "parsing time {} as {}: cannot parse {} as {}",
            go::quote(self.whole),
            go::quote(LAYOUT.as_bytes()),
            go::quote(element),
            go::quote(layout.as_bytes())
        )
    }

    fn range(&self, what: &str) -> String {
        format!("parsing time {}: {what} out of range", go::quote(self.whole))
    }

    fn advance(&mut self, bytes: usize) {
        self.rest = self.rest.get(bytes..).unwrap_or_default();
    }

    fn literal(&mut self, wanted: u8, layout: &str) -> Result<(), String> {
        if self.rest.first() != Some(&wanted) {
            return Err(self.cannot(self.rest, layout));
        }
        self.advance(1);
        Ok(())
    }

    fn year(&mut self) -> Result<u32, String> {
        let mut year = 0;
        for at in 0..4 {
            let Some(value) = digit(self.rest.get(at)) else { return Err(self.cannot(self.rest, "2006")) };
            year = year * 10 + value;
        }
        self.advance(4);
        Ok(year)
    }

    /// Two digits.
    fn fixed(&mut self, layout: &str) -> Result<u32, String> {
        let (Some(tens), Some(units)) = (digit(self.rest.first()), digit(self.rest.get(1))) else {
            return Err(self.cannot(self.rest, layout));
        };
        self.advance(2);
        Ok(tens * 10 + units)
    }

    /// One or two digits, under 24.
    fn hour(&mut self) -> Result<u32, String> {
        let Some(first) = digit(self.rest.first()) else { return Err(self.cannot(self.rest, "15")) };
        let hour = match digit(self.rest.get(1)) {
            Some(second) => {
                self.advance(2);
                first * 10 + second
            }
            None => {
                self.advance(1);
                first
            }
        };
        if hour >= 24 { Err(self.range("hour")) } else { Ok(hour) }
    }

    /// `.123` or `,123`, in nanoseconds; digits past the ninth are dropped.
    fn fraction(&mut self) -> u32 {
        let separated = matches!(self.rest.first(), Some(b'.' | b',')) && digit(self.rest.get(1)).is_some();
        if !separated {
            return 0;
        }
        self.advance(1);
        let mut nanos = 0;
        let mut scale = 100_000_000;
        while let Some(value) = digit(self.rest.first()) {
            nanos += value * scale;
            scale /= 10;
            self.advance(1);
        }
        nanos
    }

    /// `Z` or `+hh:mm`, in seconds east of UTC.
    fn offset(&mut self) -> Result<i32, String> {
        const LAYOUT: &str = "Z07:00";
        if self.rest.first() == Some(&b'Z') {
            self.advance(1);
            return Ok(0);
        }
        let held = self.rest;
        let Some((&[sign, h1, h2, colon, m1, m2], after)) = held.split_first_chunk::<6>() else {
            return Err(self.cannot(held, LAYOUT));
        };
        if colon != b':' {
            return Err(self.cannot(held, LAYOUT));
        }
        self.rest = after;
        let pair = |a: u8, b: u8| Some(digit(Some(&a))? * 10 + digit(Some(&b))?);
        let hours = pair(h1, h2);
        let minutes = hours.and_then(|_| pair(m1, m2));
        if hours.is_some_and(|h| h > 24) {
            return Err(self.range("time zone offset hour"));
        }
        if minutes.is_some_and(|m| m > 60) {
            return Err(self.range("time zone offset minute"));
        }
        let (Some(hours), Some(minutes), true) = (hours, minutes, matches!(sign, b'+' | b'-')) else {
            return Err(self.cannot(held, LAYOUT));
        };
        // At most `MAX_OFFSET_S`.
        let seconds = i32::try_from((hours * 60 + minutes) * 60).unwrap_or(MAX_OFFSET_S);
        Ok(if sign == b'-' { -seconds } else { seconds })
    }
}

#[cfg(test)]
#[path = "time_tests.rs"]
mod tests;
