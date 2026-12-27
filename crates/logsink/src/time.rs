//! A log line's time: one instant, shown the ways `log.time` names.
//!
//! The instant is a [`Stamp`] (nanoseconds since the Unix epoch and the
//! local zone's offset), made by the caller, which alone knows the system's
//! zone. Everything shown here is pure arithmetic on it: the civil date is
//! the proleptic Gregorian calendar's, computed from the day count, so the
//! crate needs no time library and a formatter can be fuzzed on any instant.

use std::fmt::Write as _;

/// Nanoseconds in a second.
const NANOS: i128 = 1_000_000_000;
/// Seconds in a day.
const DAY: i64 = 86_400;

/// One instant and the offset of the zone it is shown in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    /// Nanoseconds since 1970-01-01T00:00:00Z.
    pub unix_nanos: i128,
    /// The zone's offset from UTC, in seconds east (`+3600` is UTC+1).
    pub offset_seconds: i32,
}

/// What `log.time` shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TimeStyle {
    /// The format's own: `HH:MM:SS.mmm` for `text` and `color`, `UNIXMS` for
    /// `json`, RFC 3339 for `jsonl`.
    #[default]
    Default,
    /// No time at all (`log.time: ""`, as go2rtc's).
    None,
    /// Milliseconds since the epoch, a number.
    UnixMs,
    /// Microseconds since the epoch, a number.
    UnixMicro,
    /// Nanoseconds since the epoch, a number.
    UnixNano,
    /// RFC 3339 with the zone's offset (`2026-12-14T17:36:40.927+01:00`), the
    /// fraction as Go's `RFC3339Nano` writes it: no trailing zeros.
    Rfc3339,
}

impl TimeStyle {
    /// Reads `log.time`: `None` for a value that is not a style. An absent
    /// key is [`TimeStyle::Default`], an empty one [`TimeStyle::None`].
    /// Case is ignored (`unixms` works as go2rtc's `UNIXMS`).
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_uppercase().as_str() {
            "" => Some(Self::None),
            "UNIXMS" | "UNIX_MS" => Some(Self::UnixMs),
            "UNIXMICRO" | "UNIX_MICRO" => Some(Self::UnixMicro),
            "UNIXNANO" | "UNIX_NANO" => Some(Self::UnixNano),
            "RFC3339" | "RFC3339NANO" => Some(Self::Rfc3339),
            _ => None,
        }
    }

    /// The names `log.time` takes, for the message that refuses another.
    pub const NAMES: &'static str = "UNIXMS, UNIXMICRO, UNIXNANO, RFC3339 or empty";

    /// Whether the style is a number a JSON line writes unquoted.
    pub fn is_number(self) -> bool {
        matches!(self, Self::UnixMs | Self::UnixMicro | Self::UnixNano)
    }
}

impl Stamp {
    /// The epoch number of a numeric style (floored: before 1970 too); `None`
    /// for the others.
    pub fn number(&self, style: TimeStyle) -> Option<i128> {
        match style {
            TimeStyle::UnixMs => Some(self.unix_nanos.div_euclid(1_000_000)),
            TimeStyle::UnixMicro => Some(self.unix_nanos.div_euclid(1_000)),
            TimeStyle::UnixNano => Some(self.unix_nanos),
            _ => None,
        }
    }

    /// Whole seconds since the epoch, in the zone's wall clock, and the
    /// nanoseconds after them.
    fn local(&self) -> (i64, u32) {
        let seconds = self.unix_nanos.div_euclid(NANOS);
        let nanos = u32::try_from(self.unix_nanos.rem_euclid(NANOS)).unwrap_or(0);
        let local = seconds.saturating_add(i128::from(self.offset_seconds));
        (i64::try_from(local).unwrap_or(if local < 0 { i64::MIN / 2 } else { i64::MAX / 2 }), nanos)
    }

    /// `HH:MM:SS.mmm`, the zone's wall clock (what openIVR parses).
    pub fn clock(&self) -> String {
        let (local, nanos) = self.local();
        let (hour, minute, second) = clock_of(local);
        format!("{hour:02}:{minute:02}:{second:02}.{:03}", nanos / 1_000_000)
    }

    /// RFC 3339 with the zone's offset, `Z` for UTC, the fraction without
    /// trailing zeros (and without the dot when it is zero).
    pub fn rfc3339(&self) -> String {
        let (local, nanos) = self.local();
        let (year, month, day) = civil_of(local.div_euclid(DAY));
        let (hour, minute, second) = clock_of(local);
        let mut out = format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}");
        if nanos != 0 {
            let fraction = format!("{nanos:09}");
            out.push('.');
            out.push_str(fraction.trim_end_matches('0'));
        }
        if self.offset_seconds == 0 {
            out.push('Z');
        } else {
            let offset = self.offset_seconds.unsigned_abs();
            let sign = if self.offset_seconds < 0 { '-' } else { '+' };
            let _ = write!(out, "{sign}{:02}:{:02}", offset / 3600, offset % 3600 / 60);
        }
        out
    }

    /// The time as a text line shows it (no quotes): `None` when the style
    /// is [`TimeStyle::None`]; `default` is what [`TimeStyle::Default`] shows.
    pub fn show(&self, style: TimeStyle, default: TimeStyle) -> Option<String> {
        let style = if style == TimeStyle::Default { default } else { style };
        match style {
            TimeStyle::None => None,
            TimeStyle::Rfc3339 => Some(self.rfc3339()),
            TimeStyle::Default => Some(self.clock()),
            number => self.number(number).map(|n| n.to_string()),
        }
    }
}

/// Hour, minute and second of a second count since the epoch.
fn clock_of(local: i64) -> (i64, i64, i64) {
    let in_day = local.rem_euclid(DAY);
    (in_day / 3600, in_day % 3600 / 60, in_day % 60)
}

/// Year, month and day of a day count since 1970-01-01 (the proleptic
/// Gregorian calendar; Howard Hinnant's `civil_from_days`).
fn civil_of(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 { shifted_month + 3 } else { shifted_month - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn at(seconds: i64, nanos: i128, offset_seconds: i32) -> Stamp {
        Stamp { unix_nanos: i128::from(seconds) * NANOS + nanos, offset_seconds }
    }

    /// A `time` go2rtc 1.9.15 wrote (1797266188429 ms is
    /// 2026-12-14T16:36:28.429Z).
    #[test]
    fn go2rtcs_own_number_is_the_known_instant() {
        let stamp = at(1_797_266_188, 429_000_000, 0);
        assert_eq!(stamp.rfc3339(), "2026-12-14T16:36:28.429Z");
        assert_eq!(stamp.number(TimeStyle::UnixMs), Some(1_797_266_188_429));
        assert_eq!(stamp.number(TimeStyle::UnixMicro), Some(1_797_266_188_429_000));
        assert_eq!(stamp.number(TimeStyle::UnixNano), Some(1_797_266_188_429_000_000));
    }

    #[test]
    fn the_wall_clock_is_the_zones() {
        assert_eq!(at(1_797_266_188, 6_000_000, 3600).clock(), "17:36:28.006");
        assert_eq!(at(1_797_266_188, 0, -(5 * 3600 + 1800)).clock(), "11:06:28.000");
    }

    #[test]
    fn rfc3339_has_the_offset_and_goes_no_further_than_the_fraction() {
        assert_eq!(at(1_797_266_188, 0, 3600).rfc3339(), "2026-12-14T17:36:28+01:00");
        assert_eq!(at(1_797_266_188, 120_000_000, -(5 * 3600 + 1800)).rfc3339(), "2026-12-14T11:06:28.12-05:30");
        assert_eq!(at(1_797_266_188, 1, 0).rfc3339(), "2026-12-14T16:36:28.000000001Z");
    }

    #[test]
    fn the_calendar_is_right_at_its_edges() {
        assert_eq!(at(0, 0, 0).rfc3339(), "1970-01-01T00:00:00Z");
        assert_eq!(at(-1, 0, 0).rfc3339(), "1969-12-31T23:59:59Z");
        // 2000-02-29 (a leap day of a year divisible by 400) and 2100-03-01 (no leap day).
        assert_eq!(at(951_782_400, 0, 0).rfc3339(), "2000-02-29T00:00:00Z");
        assert_eq!(at(4_107_542_400, 0, 0).rfc3339(), "2100-03-01T00:00:00Z");
        // The offset carries over midnight.
        assert_eq!(at(951_782_400 - 1, 0, 3600).rfc3339(), "2000-02-29T00:59:59+01:00");
    }

    #[test]
    fn an_instant_before_the_epoch_floors() {
        let stamp = Stamp { unix_nanos: -1, offset_seconds: 0 };
        assert_eq!(stamp.rfc3339(), "1969-12-31T23:59:59.999999999Z");
        assert_eq!(stamp.number(TimeStyle::UnixMs), Some(-1));
        assert_eq!(stamp.clock(), "23:59:59.999");
    }

    #[test]
    fn any_instant_at_all_is_shown_without_a_panic() {
        for nanos in [i128::MIN, i128::MAX, 0, i128::from(i64::MAX) * NANOS] {
            for offset in [i32::MIN, i32::MAX, 0] {
                let stamp = Stamp { unix_nanos: nanos, offset_seconds: offset };
                let _ = (stamp.clock(), stamp.rfc3339());
            }
        }
    }

    #[test]
    fn the_style_names_are_go2rtcs_and_an_empty_value_is_no_time() {
        assert_eq!(TimeStyle::parse("UNIXMS"), Some(TimeStyle::UnixMs));
        assert_eq!(TimeStyle::parse("unixnano"), Some(TimeStyle::UnixNano));
        assert_eq!(TimeStyle::parse("RFC3339"), Some(TimeStyle::Rfc3339));
        assert_eq!(TimeStyle::parse(""), Some(TimeStyle::None));
        assert_eq!(TimeStyle::parse("15:04:05"), None);
    }

    #[test]
    fn show_follows_the_style_then_the_formats_default() {
        let stamp = at(1_797_266_188, 429_000_000, 0);
        assert_eq!(stamp.show(TimeStyle::Default, TimeStyle::Default).unwrap(), "16:36:28.429");
        assert_eq!(stamp.show(TimeStyle::Default, TimeStyle::UnixMs).unwrap(), "1797266188429");
        assert_eq!(stamp.show(TimeStyle::None, TimeStyle::UnixMs), None);
        assert_eq!(stamp.show(TimeStyle::Rfc3339, TimeStyle::Default).unwrap(), "2026-12-14T16:36:28.429Z");
    }
}
