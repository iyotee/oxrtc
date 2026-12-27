//! The text of a slate: a template with placeholders, expanded into at most
//! [`MAX_TEXT`] bytes of printable text.
//!
//! | Placeholder | Becomes |
//! |---|---|
//! | `%name` | the stream's name |
//! | `%since` | the wall time the source went away (`HH:MM:SS`, with the date when it is not today) |
//! | `%elapsed` | how long it has been away (`42 s`, `3 min 05 s`, `2 h 07 min`, `1 d 4 h`) |
//! | `%time` | the wall time now (`HH:MM:SS`) |
//! | `%cause` | the word for why the slate is up (`connecting`, `away`, `refused`, `failed`, `maintenance`) |
//! | `%%` | a percent sign |
//!
//! Any other `%x` is kept as typed. The template, the name and the cause come
//! from the configuration file, the API and a stream's name, so nothing here
//! trusts them: control characters are dropped (a newline in the template is
//! a line break, in a name it is a space), the output is cut at a character
//! boundary and the expansion never reads more than [`MAX_TEMPLATE`] bytes of
//! template.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Most bytes of text a slate shows (after expansion).
pub const MAX_TEXT: usize = 256;

/// Most bytes of a template read: four times the output, so that a template
/// of placeholders that expand to nothing is still bounded.
pub const MAX_TEMPLATE: usize = 4 * MAX_TEXT;

/// What the placeholders stand for.
#[derive(Debug, Clone, Copy)]
pub struct Values<'a> {
    /// The stream's name (`%name`).
    pub name: &'a str,
    /// The word for the cause (`%cause`).
    pub cause: &'a str,
    /// When the source went away (`%since`).
    pub since: SystemTime,
    /// Now (`%time`, and `%elapsed` against `since`).
    pub now: SystemTime,
    /// The offset of the local time from UTC, in minutes, for `%since` and
    /// `%time` (the binary knows the zone; this crate has no time-zone data).
    pub utc_offset_minutes: i32,
}

/// Expands `template` with `values`.
pub fn expand(template: &str, values: &Values<'_>) -> String {
    let template = cut(template, MAX_TEMPLATE);
    let mut out = String::new();
    let mut chars = template.chars().peekable();
    while let Some(c) = chars.next() {
        if out.len() >= MAX_TEXT {
            break;
        }
        if c != '%' {
            push(&mut out, c, true);
            continue;
        }
        let rest: String = chars.clone().take(7).collect();
        if rest.starts_with('%') {
            chars.next();
            out.push('%');
            continue;
        }
        let known: [(&str, String); 5] = [
            ("elapsed", elapsed(values.now.duration_since(values.since).unwrap_or(Duration::ZERO))),
            ("since", since(values)),
            ("name", plain(values.name)),
            ("cause", plain(values.cause)),
            ("time", clock(values.now, values.utc_offset_minutes)),
        ];
        match known.iter().find(|(word, _)| rest.starts_with(word)) {
            Some((word, text)) => {
                for _ in 0..word.chars().count() {
                    chars.next();
                }
                for t in text.chars() {
                    push(&mut out, t, false);
                }
            }
            None => out.push('%'),
        }
    }
    cut(&out, MAX_TEXT).to_string()
}

/// The longest prefix of `text` of at most `max` bytes, on a character boundary.
fn cut(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.get(..end).unwrap_or("")
}

/// Appends `c` unless it is a control character; a newline is kept only when
/// `newline` (the template's own), a tab is a space.
fn push(out: &mut String, c: char, newline: bool) {
    match c {
        '\n' if newline => out.push('\n'),
        '\n' | '\t' => out.push(' '),
        c if c.is_control() => {}
        c => out.push(c),
    }
}

/// A name or a word as one line of printable text.
fn plain(text: &str) -> String {
    let mut out = String::new();
    for c in cut(text, MAX_TEXT).chars() {
        push(&mut out, c, false);
    }
    out
}

/// How long, as a person says it.
pub fn elapsed(away: Duration) -> String {
    let s = away.as_secs();
    match s {
        0..=59 => format!("{s} s"),
        60..=3599 => format!("{} min {:02} s", s / 60, s % 60),
        3600..=86_399 => format!("{} h {:02} min", s / 3600, s % 3600 / 60),
        _ => format!("{} d {} h", s / 86_400, s % 86_400 / 3600),
    }
}

/// `HH:MM:SS` of `at` in the zone `offset_minutes` east of UTC.
pub fn clock(at: SystemTime, offset_minutes: i32) -> String {
    let local = local_seconds(at, offset_minutes);
    let day_seconds = local.rem_euclid(86_400);
    format!("{:02}:{:02}:{:02}", day_seconds / 3600, day_seconds % 3600 / 60, day_seconds % 60)
}

/// `%since`: the time alone when it is today's, else the date too.
fn since(values: &Values<'_>) -> String {
    let then = local_seconds(values.since, values.utc_offset_minutes);
    let now = local_seconds(values.now, values.utc_offset_minutes);
    let time = clock(values.since, values.utc_offset_minutes);
    if then.div_euclid(86_400) == now.div_euclid(86_400) {
        return time;
    }
    let (year, month, day) = civil(then.div_euclid(86_400));
    format!("{year:04}-{month:02}-{day:02} {time}")
}

/// Seconds since 1970-01-01 00:00 local time (negative before it).
fn local_seconds(at: SystemTime, offset_minutes: i32) -> i64 {
    let utc = match at.duration_since(UNIX_EPOCH) {
        Ok(after) => i64::try_from(after.as_secs()).unwrap_or(i64::MAX / 2),
        Err(before) => -i64::try_from(before.duration().as_secs()).unwrap_or(i64::MAX / 2),
    };
    utc.saturating_add(i64::from(offset_minutes.clamp(-14 * 60, 14 * 60)) * 60)
}

/// The civil date of a day number (days since 1970-01-01), proleptic
/// Gregorian: Howard Hinnant's `civil_from_days`, from his published
/// description of the algorithm.
fn civil(days: i64) -> (i64, i64, i64) {
    let z = days.saturating_add(719_468);
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(secs: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(secs)
    }

    fn values<'a>(name: &'a str) -> Values<'a> {
        // 2026-12-14 12:00:00 UTC, away since 11:56:55.
        Values { name, cause: "away", since: at(1_797_249_415), now: at(1_797_249_600), utc_offset_minutes: 0 }
    }

    #[test]
    fn every_placeholder_is_expanded() {
        let v = values("garden");
        let text = expand("%name is %cause since %since (%elapsed), now %time 100%%", &v);
        assert_eq!(text, "garden is away since 11:56:55 (3 min 05 s), now 12:00:00 100%");
    }

    #[test]
    fn an_unknown_placeholder_and_a_lone_percent_stay_as_typed() {
        let v = values("a");
        assert_eq!(expand("%zz 5% %", &v), "%zz 5% %");
    }

    #[test]
    fn the_zone_moves_the_clock_and_the_date_shows_when_it_is_not_today() {
        let mut v = values("a");
        v.utc_offset_minutes = 120;
        assert_eq!(expand("%time", &v), "14:00:00");
        v.since = at(1_797_249_600 - 3 * 86_400);
        assert_eq!(expand("%since", &v), "2026-12-11 14:00:00");
        v.utc_offset_minutes = -(12 * 60 + 1);
        assert_eq!(expand("%time", &v), "23:59:00");
    }

    #[test]
    fn the_civil_date_is_right_across_leap_years_and_before_1970() {
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(19_782), (2024, 2, 29));
        assert_eq!(civil(11_016), (2000, 2, 29));
        assert_eq!(civil(-1), (1969, 12, 31));
        assert_eq!(civil(-719_468), (0, 3, 1));
    }

    #[test]
    fn elapsed_reads_as_a_person_says_it() {
        assert_eq!(elapsed(Duration::from_millis(900)), "0 s");
        assert_eq!(elapsed(Duration::from_secs(59)), "59 s");
        assert_eq!(elapsed(Duration::from_secs(3599)), "59 min 59 s");
        assert_eq!(elapsed(Duration::from_secs(7620)), "2 h 07 min");
        assert_eq!(elapsed(Duration::from_secs(100_000)), "1 d 3 h");
    }

    #[test]
    fn a_time_in_the_future_is_zero_elapsed() {
        let mut v = values("a");
        v.since = v.now + Duration::from_secs(60);
        assert_eq!(expand("%elapsed", &v), "0 s");
    }

    #[test]
    fn control_characters_never_reach_the_picture() {
        let v = values("a\u{1b}[31m\nb\tc\0");
        assert_eq!(expand("x\u{7}\r%name\ny", &v), "xa[31m b c\ny");
    }

    #[test]
    fn the_output_is_bounded_on_a_character_boundary() {
        let long_name = "é".repeat(500);
        let v = values(&long_name);
        let text = expand("%name%name", &v);
        assert!(text.len() <= MAX_TEXT, "{}", text.len());
        assert!(text.chars().all(|c| c == 'é'));
        let long = "ü".repeat(3000);
        assert!(expand(&long, &v).len() <= MAX_TEXT);
        assert_eq!(expand(&"%".repeat(5000), &v).len(), MAX_TEXT.min(5000));
    }
}
