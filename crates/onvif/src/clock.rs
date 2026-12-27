//! The device's clock (F18 OVA2): how far a camera's UTC is from ours, and
//! the date and time forms the protocol uses to say it.
//!
//! A WS-Security `PasswordDigest` carries the sender's `Created` time, and a
//! device refuses a token whose `Created` is more than a few minutes from its
//! own clock. A camera that was never given the time (a factory default of
//! 1970, or a wrong time zone) refuses every token a client builds from the
//! client's own clock, so the client reads the camera's clock once with
//! `GetSystemDateAndTime` (the one operation a device must answer without
//! authentication), keeps the difference as a [`DeviceClock`], and builds
//! every later token from the camera's time instead of its own.
//!
//! Sans-I/O: the caller supplies the times of the exchange, this module never
//! reads a clock.

use crate::tree::Node;
use crate::xml::Limits;

/// The longest date-time or time-zone text this module reads.
const MAX_TEXT: usize = 64;

/// The difference between a device's UTC and ours, in whole seconds
/// (`device - local`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DeviceClock {
    offset_secs: i64,
}

impl DeviceClock {
    /// A device whose clock agrees with ours.
    pub const ZERO: DeviceClock = DeviceClock { offset_secs: 0 };

    /// A device `offset_secs` ahead of us (negative: behind).
    pub const fn new(offset_secs: i64) -> DeviceClock {
        DeviceClock { offset_secs }
    }

    /// The offset in seconds (`device - local`).
    pub const fn offset_secs(self) -> i64 {
        self.offset_secs
    }

    /// The device's UTC (Unix seconds) at the moment our own UTC is
    /// `local_unix`.
    pub const fn device_time(self, local_unix: i64) -> i64 {
        local_unix.saturating_add(self.offset_secs)
    }

    /// The clock read from one `GetSystemDateAndTime` exchange: the device
    /// said `device_utc` (Unix seconds, a whole second, so its real time is
    /// taken as the middle of that second) at some moment between our
    /// sending the request at `sent_ms` and reading the answer at
    /// `received_ms` (Unix milliseconds); the answer was composed in the
    /// middle of that interval, the best estimate there is.
    pub fn from_exchange(device_utc: i64, sent_ms: i64, received_ms: i64) -> DeviceClock {
        let (lo, hi) = if sent_ms <= received_ms { (sent_ms, received_ms) } else { (received_ms, sent_ms) };
        let midpoint_ms = lo.saturating_add(hi.saturating_sub(lo) / 2);
        let device_ms = device_utc.saturating_mul(1000).saturating_add(500);
        let offset_ms = device_ms.saturating_sub(midpoint_ms);
        DeviceClock { offset_secs: offset_ms.saturating_add(500).div_euclid(1000) }
    }
}

/// A calendar date and a time of day, as the protocol writes them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DateTime {
    /// Four-digit year.
    pub year: i64,
    /// 1 to 12.
    pub month: u32,
    /// 1 to 31.
    pub day: u32,
    /// 0 to 23.
    pub hour: u32,
    /// 0 to 59.
    pub minute: u32,
    /// 0 to 59.
    pub second: u32,
}

impl DateTime {
    /// This date and time read as UTC, in Unix seconds; `None` when a field
    /// is out of range (month 13, the 30th of February, hour 24...).
    pub fn unix_as_utc(&self) -> Option<i64> {
        if !(1..=12).contains(&self.month) || self.hour > 23 || self.minute > 59 || self.second > 59 {
            return None;
        }
        if self.day == 0 || self.day > days_in_month(self.year, self.month) {
            return None;
        }
        let days = days_from_civil(self.year, self.month, self.day);
        Some(days * 86_400 + i64::from(self.hour) * 3600 + i64::from(self.minute) * 60 + i64::from(self.second))
    }
}

impl DateTime {
    /// The UTC date and time of `unix` seconds: what a device writes in
    /// `GetSystemDateAndTimeResponse` (OVC1).
    pub fn from_unix(unix: i64) -> DateTime {
        let secs = unix.rem_euclid(86_400);
        let (year, month, day) = civil_from_days(unix.div_euclid(86_400));
        let part = |n: i64| u32::try_from(n).unwrap_or(0);
        DateTime { year, month, day, hour: part(secs / 3600), minute: part(secs % 3600 / 60), second: part(secs % 60) }
    }
}

/// The days from 1970-01-01 to the given civil date (negative before it).
pub fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = i64::from((month + 9) % 12);
    let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The civil date of the day `days` after 1970-01-01.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        _ => 28,
    }
}

/// `unix` as the form every camera takes in a `Created` element:
/// `2026-12-01T10:15:30Z`, UTC to the second.
pub fn format_utc(unix: i64) -> String {
    let days = unix.div_euclid(86_400);
    let secs = unix.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", secs / 3600, secs % 3600 / 60, secs % 60)
}

/// An `xs:dateTime` (`2026-12-01T10:15:30Z`, with a fraction of a second, a
/// `+01:00` zone, or no zone at all, read as UTC) as Unix seconds; the
/// fraction is dropped. `None` when it is not one.
pub fn parse_xs_datetime(text: &str) -> Option<i64> {
    let text = text.trim();
    if text.len() > MAX_TEXT || !text.is_ascii() {
        return None;
    }
    let (date, rest) = text.split_once(['T', 't'])?;
    let mut dparts = date.rsplitn(3, '-');
    let day: u32 = dparts.next()?.parse().ok()?;
    let month: u32 = dparts.next()?.parse().ok()?;
    let year_text = dparts.next()?;
    let year: i64 = year_text.parse().ok()?;
    if year_text.len() < 4 {
        return None;
    }
    // The zone is the part after a 'Z', or after the last '+' or '-' of the time.
    let (time, zone_secs) = match rest.find(['Z', 'z', '+', '-']) {
        None => (rest, 0),
        Some(i) => {
            let (time, zone) = rest.split_at(i);
            let secs = match zone.get(..1)? {
                "Z" | "z" if zone.len() == 1 => 0,
                sign @ ("+" | "-") => {
                    let (h, m) = zone.get(1..)?.split_once(':')?;
                    let (h, m): (i64, i64) = (h.parse().ok()?, m.parse().ok()?);
                    if h > 14 || m > 59 {
                        return None;
                    }
                    let east = h * 3600 + m * 60;
                    if sign == "+" { east } else { -east }
                }
                _ => return None,
            };
            (time, secs)
        }
    };
    let mut tparts = time.splitn(3, ':');
    let hour: u32 = tparts.next()?.parse().ok()?;
    let minute: u32 = tparts.next()?.parse().ok()?;
    let sec_text = tparts.next()?;
    let whole = sec_text.split('.').next()?;
    let second: u32 = whole.parse().ok()?;
    if let Some((_, frac)) = sec_text.split_once('.')
        && (frac.is_empty() || !frac.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    let local = DateTime { year, month, day, hour, minute, second }.unix_as_utc()?;
    Some(local - zone_secs)
}

/// A POSIX `TZ` string's UTC offset in seconds east of UTC, for the moment
/// `dst` says whether summer time is in force: `CST-8` is +8 h, `GMT+01:00`
/// is -1 h (POSIX counts west), `EST5EDT,M3.2.0,M11.1.0` is -5 h (-4 h
/// under `dst`). `None` when the text is not one. The transition rules are
/// not read: the device says by `DaylightSavings` whether they apply now.
pub fn parse_posix_tz(tz: &str, dst: bool) -> Option<i64> {
    let tz = tz.trim();
    if tz.len() > MAX_TEXT || !tz.is_ascii() {
        return None;
    }
    let (std_name, rest) = split_name(tz)?;
    if std_name.len() < 3 && !tz.starts_with('<') {
        return None;
    }
    let (std_text, rest) = split_offset(rest);
    let std_east = match std_text {
        Some(text) => -parse_hms(text)?,
        None => 0,
    };
    if !dst || rest.is_empty() || rest.starts_with(',') {
        return Some(std_east);
    }
    let (_, rest) = split_name(rest)?;
    let (dst_text, _) = split_offset(rest);
    match dst_text {
        Some(text) => Some(-parse_hms(text)?),
        None => Some(std_east + 3600),
    }
}

fn split_name(s: &str) -> Option<(&str, &str)> {
    if let Some(inner) = s.strip_prefix('<') {
        let end = inner.find('>')?;
        return Some((inner.get(..end)?, inner.get(end + 1..)?));
    }
    let end = s.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(s.len());
    if end == 0 {
        return None;
    }
    Some((s.get(..end)?, s.get(end..)?))
}

/// The offset text at the head of `s` (`+8`, `-05:30`, `1:00:00`), and what
/// follows it.
fn split_offset(s: &str) -> (Option<&str>, &str) {
    let end = s.find(|c: char| !(c.is_ascii_digit() || c == ':' || c == '+' || c == '-')).unwrap_or(s.len());
    if end == 0 {
        return (None, s);
    }
    (s.get(..end), s.get(end..).unwrap_or(""))
}

/// `[+-]hh[:mm[:ss]]` in seconds, signed.
fn parse_hms(text: &str) -> Option<i64> {
    let (sign, digits) = match text.as_bytes().first()? {
        b'-' => (-1, text.get(1..)?),
        b'+' => (1, text.get(1..)?),
        _ => (1, text),
    };
    let mut parts = digits.splitn(3, ':');
    let h: i64 = parts.next()?.parse().ok()?;
    let m: i64 = parts.next().map_or(Some(0), |p| p.parse().ok())?;
    let s: i64 = parts.next().map_or(Some(0), |p| p.parse().ok())?;
    if h > 24 || m > 59 || s > 59 {
        return None;
    }
    Some(sign * (h * 3600 + m * 60 + s))
}

/// The `TZ` string a device reports for a zone `east_secs` east of UTC, in
/// the POSIX form (`GMT-08:00` is eight hours east: the sign is inverted).
pub fn posix_tz(east_secs: i64) -> String {
    let sign = if east_secs > 0 { '-' } else { '+' };
    let minutes = east_secs.unsigned_abs() / 60;
    format!("GMT{sign}{:02}:{:02}", minutes / 60, minutes % 60)
}

/// What `GetSystemDateAndTimeResponse` says.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SystemDateTime {
    /// `Manual` or `NTP`, when the device says.
    pub date_time_type: Option<String>,
    /// Whether summer time is in force.
    pub daylight_savings: bool,
    /// The `TimeZone/TZ` text.
    pub tz: Option<String>,
    /// The `UTCDateTime`, when present and filled in.
    pub utc: Option<DateTime>,
    /// The `LocalDateTime`, when present and filled in.
    pub local: Option<DateTime>,
}

impl SystemDateTime {
    /// Reads the response element (the operation element of the envelope's
    /// body, `GetSystemDateAndTimeResponse`). Elements are found by local
    /// name: cameras differ on prefixes, and some on the namespace itself.
    pub fn from_body(body: &Node) -> SystemDateTime {
        let root = descend(body, "SystemDateAndTime").unwrap_or(body);
        SystemDateTime {
            date_time_type: descend(root, "DateTimeType").map(|n| n.text_of().to_string()),
            daylight_savings: descend(root, "DaylightSavings")
                .is_some_and(|n| n.text_of().eq_ignore_ascii_case("true")),
            tz: descend(root, "TimeZone")
                .and_then(|n| descend(n, "TZ"))
                .map(|n| n.text_of().to_string())
                .filter(|t| !t.is_empty()),
            utc: descend(root, "UTCDateTime").and_then(read_date_time),
            local: descend(root, "LocalDateTime").and_then(read_date_time),
        }
    }

    /// Parses a whole `GetSystemDateAndTime` answer (an envelope).
    pub fn parse(data: &[u8], limits: Limits) -> Result<SystemDateTime, crate::soap::Error> {
        let envelope = crate::soap::Envelope::parse(data, limits)?;
        Ok(SystemDateTime::from_body(&envelope.body))
    }

    /// The device's UTC in Unix seconds: its `UTCDateTime`, else its
    /// `LocalDateTime` brought back to UTC by its `TZ` (a camera that gives
    /// only local time and no zone is read as being on UTC).
    pub fn device_utc(&self) -> Option<i64> {
        if let Some(utc) = self.utc.and_then(|d| d.unix_as_utc()) {
            return Some(utc);
        }
        let local = self.local.and_then(|d| d.unix_as_utc())?;
        let east = match &self.tz {
            Some(tz) => parse_posix_tz(tz, self.daylight_savings).unwrap_or(0),
            None => 0,
        };
        Some(local - east)
    }

    /// The [`DeviceClock`] of one exchange: this answer, got between `sent_ms`
    /// and `received_ms` (our Unix milliseconds). `None` when the answer
    /// holds no usable time.
    pub fn clock(&self, sent_ms: i64, received_ms: i64) -> Option<DeviceClock> {
        Some(DeviceClock::from_exchange(self.device_utc()?, sent_ms, received_ms))
    }
}

/// The first descendant named `local`, breadth by depth (the element itself
/// is not a candidate), at most five levels down.
fn descend<'a>(node: &'a Node, local: &str) -> Option<&'a Node> {
    fn go<'a>(node: &'a Node, local: &str, depth: u8) -> Option<&'a Node> {
        if depth == 0 {
            return None;
        }
        node.children
            .iter()
            .find(|c| c.name.local == local)
            .or_else(|| node.children.iter().find_map(|c| go(c, local, depth - 1)))
    }
    go(node, local, 5)
}

fn read_date_time(node: &Node) -> Option<DateTime> {
    let number = |parent: &Node, name: &str| -> Option<i64> { descend(parent, name)?.text_of().parse().ok() };
    let date = descend(node, "Date")?;
    let time = descend(node, "Time")?;
    let year = number(date, "Year")?;
    let month = u32::try_from(number(date, "Month")?).ok()?;
    let day = u32::try_from(number(date, "Day")?).ok()?;
    if year == 0 && month == 0 && day == 0 {
        return None; // a device that has no time yet sends zeros
    }
    Some(DateTime {
        year,
        month,
        day,
        hour: u32::try_from(number(time, "Hour")?).ok()?,
        minute: u32::try_from(number(time, "Minute")?).ok()?,
        second: u32::try_from(number(time, "Second")?).ok()?,
    })
}

#[cfg(test)]
#[path = "clock_tests.rs"]
mod tests;
