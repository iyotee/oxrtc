//! ISO 8601 date-times of `EXT-X-PROGRAM-DATE-TIME` and `EXT-X-DATERANGE`, as
//! microseconds since the Unix epoch.

/// Days since 1970-01-01 of a proleptic Gregorian date (Hinnant's algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The date of a day count (the inverse of [`days_from_civil`]).
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

fn is_leap(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

fn days_in_month(y: i64, m: i64) -> i64 {
    match m {
        2 if is_leap(y) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// A fixed number of ASCII digits at the start of `text`.
fn digits(text: &str, n: usize) -> Option<(i64, &str)> {
    let (head, tail) = text.split_at_checked(n)?;
    if !head.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((head.parse().ok()?, tail))
}

/// `2020-01-02T03:04:05.678Z`, with `+hh:mm`, `+hhmm`, `+hh` or no zone
/// (taken as UTC), a space or a lowercase `t` for the `T`, and any number of
/// fraction digits (the sixth is the last kept). `None` for anything else.
pub(crate) fn parse(text: &str) -> Option<i64> {
    let (year, rest) = digits(text, 4)?;
    let rest = rest.strip_prefix('-')?;
    let (month, rest) = digits(rest, 2)?;
    let rest = rest.strip_prefix('-')?;
    let (day, rest) = digits(rest, 2)?;
    let rest = rest.strip_prefix(['T', 't', ' '])?;
    let (hour, rest) = digits(rest, 2)?;
    let rest = rest.strip_prefix(':')?;
    let (minute, rest) = digits(rest, 2)?;
    let rest = rest.strip_prefix(':')?;
    let (second, mut rest) = digits(rest, 2)?;
    let mut micros: i64 = 0;
    if let Some(frac) = rest.strip_prefix('.') {
        let n = frac.bytes().take_while(u8::is_ascii_digit).count();
        if n == 0 {
            return None;
        }
        let (digits_part, tail) = frac.split_at_checked(n)?;
        for i in 0..6 {
            micros = micros * 10 + digits_part.as_bytes().get(i).map_or(0, |b| i64::from(b - b'0'));
        }
        rest = tail;
    }
    let offset_minutes = match rest {
        "" | "Z" | "z" => 0,
        zone => {
            let sign = match zone.as_bytes().first()? {
                b'+' => 1,
                b'-' => -1,
                _ => return None,
            };
            let body = zone.get(1..)?;
            let (h, tail) = digits(body, 2)?;
            let tail = tail.strip_prefix(':').unwrap_or(tail);
            let m = if tail.is_empty() { 0 } else { digits(tail, 2).filter(|(_, t)| t.is_empty())?.0 };
            if h > 23 || m > 59 {
                return None;
            }
            sign * (h * 60 + m)
        }
    };
    if !(1..=12).contains(&month)
        || day < 1
        || day > days_in_month(year, month)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let days = days_from_civil(year, month, day);
    let seconds = days * 86_400 + hour * 3600 + minute * 60 + second.min(59) - offset_minutes * 60;
    // Years 0001 to 9999 only: the canonical text has four digits.
    if seconds < days_from_civil(1, 1, 1) * 86_400 || seconds >= days_from_civil(10_000, 1, 1) * 86_400 {
        return None;
    }
    seconds.checked_mul(1_000_000)?.checked_add(micros)
}

/// The canonical text of a date-time: `YYYY-MM-DDThh:mm:ss.ffffffZ`.
pub(crate) fn format(micros: i64) -> String {
    let seconds = micros.div_euclid(1_000_000);
    let frac = micros.rem_euclid(1_000_000);
    let (y, m, d) = civil_from_days(seconds.div_euclid(86_400));
    let s = seconds.rem_euclid(86_400);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{frac:06}Z", s / 3600, s % 3600 / 60, s % 60)
}
