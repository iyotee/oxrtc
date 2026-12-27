//! RFC 3339 UTC timestamps with milliseconds, from Unix milliseconds. Done
//! here because the crate needs nothing else from a date library.

const MS_PER_DAY: u64 = 86_400_000;
/// 9999-12-31T23:59:59.999Z: the last instant RFC 3339 can write with four digits.
const MAX_MS: u64 = 253_402_300_799_999;

/// `2026-12-14T08:30:00.123Z` for `unix_ms` since 1970-01-01T00:00:00Z
/// (clamped to year 9999).
#[must_use]
pub fn format(unix_ms: u64) -> String {
    let ms = unix_ms.min(MAX_MS);
    let days = ms / MS_PER_DAY;
    let rest = ms % MS_PER_DAY;
    let (year, month, day) = civil_from_days(days);
    let (secs, millis) = (rest / 1000, rest % 1000);
    let (hour, minute, second) = (secs / 3600, secs / 60 % 60, secs % 60);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

/// Days since 1970-01-01 to (year, month, day), proleptic Gregorian
/// (Howard Hinnant's `civil_from_days`).
fn civil_from_days(days: u64) -> (u64, u64, u64) {
    let z = days + 719_468;
    let era = z / 146_097;
    let day_of_era = z % 146_097;
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let mp = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    (year, month, day)
}
