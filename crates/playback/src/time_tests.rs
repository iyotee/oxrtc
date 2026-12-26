//! The words are those MediaMTX 1.21.3's playback server answered for the
//! same values (2026-12-08).
#![allow(clippy::unwrap_used)]

use proptest::prelude::*;

use super::*;

fn parsed(text: &str) -> WallTime {
    WallTime::parse(text.as_bytes()).unwrap()
}

#[test]
fn times_read_and_written() {
    for (given, written) in [
        ("1970-01-01T00:00:00Z", "1970-01-01T00:00:00Z"),
        ("2026-12-01T12:23:52.298065+01:00", "2026-12-01T12:23:52.298065+01:00"),
        ("2026-12-01T12:23:52.500000000Z", "2026-12-01T12:23:52.5Z"),
        ("2026-12-01T12:00:00+00:00", "2026-12-01T12:00:00Z"),
        ("2026-12-01T12:00:00-09:30", "2026-12-01T12:00:00-09:30"),
        // Go's looseness: a one-digit hour, a comma, digits past the ninth.
        ("2026-12-01T9:00:00,5Z", "2026-12-01T09:00:00.5Z"),
        ("2026-12-01T09:00:00.1234567899999Z", "2026-12-01T09:00:00.123456789Z"),
        ("2024-02-29T23:59:59Z", "2024-02-29T23:59:59Z"),
        ("0000-01-01T00:00:00+24:60", "0000-01-01T00:00:00+25:00"),
        ("9999-12-31T23:59:59.999999999-24:00", "9999-12-31T23:59:59.999999999-24:00"),
    ] {
        assert_eq!(parsed(given).to_string(), written, "{given}");
    }
}

#[test]
fn an_instant_is_compared_whatever_it_is_written_with() {
    assert_eq!(parsed("2026-12-01T12:00:00+01:00"), parsed("2026-12-01T11:00:00Z"));
    assert!(parsed("2026-12-01T12:00:00+01:00") < parsed("2026-12-01T11:00:00.000000001Z"));
    assert_eq!(parsed("2023-11-14T22:13:20.25Z").unix_nanos(), 1_700_000_000_250_000_000);
    assert_eq!(parsed("1969-12-31T23:59:59.5Z").unix_nanos(), -500_000_000);
}

#[test]
fn errors_are_gos() {
    let layout = r#" as "2006-01-02T15:04:05Z07:00": cannot parse "#;
    let cannot = |value: &str, element: &str, wanted: &str| {
        format!(r#"parsing time "{value}"{layout}"{element}" as "{wanted}""#)
    };
    for (given, said) in [
        ("", cannot("", "", "2006")),
        ("bad", cannot("bad", "bad", "2006")),
        ("-001-01-01T00:00:00Z", cannot("-001-01-01T00:00:00Z", "-001-01-01T00:00:00Z", "2006")),
        ("2026-12-01", cannot("2026-12-01", "", "T")),
        ("2026-1-01T00:00:00Z", cannot("2026-1-01T00:00:00Z", "1-01T00:00:00Z", "01")),
        ("2026-12-01t00:00:00Z", cannot("2026-12-01t00:00:00Z", "t00:00:00Z", "T")),
        ("2026-12-01T00:00:00z", cannot("2026-12-01T00:00:00z", "z", "Z07:00")),
        ("2026-12-01T00:00:00.Z", cannot("2026-12-01T00:00:00.Z", ".Z", "Z07:00")),
        ("2026-12-01T00:00:00+0100", cannot("2026-12-01T00:00:00+0100", "+0100", "Z07:00")),
        ("2026-12-01T12:00:00 01:00", cannot("2026-12-01T12:00:00 01:00", " 01:00", "Z07:00")),
        ("2026-13-01T00:00:00Z", r#"parsing time "2026-13-01T00:00:00Z": month out of range"#.into()),
        ("2026-02-30T00:00:00Z", r#"parsing time "2026-02-30T00:00:00Z": day out of range"#.into()),
        ("2026-12-01T24:00:00Z", r#"parsing time "2026-12-01T24:00:00Z": hour out of range"#.into()),
        ("2026-12-01T23:60:00Z", r#"parsing time "2026-12-01T23:60:00Z": minute out of range"#.into()),
        ("2026-12-01T23:00:60Z", r#"parsing time "2026-12-01T23:00:60Z": second out of range"#.into()),
        (
            "2026-12-01T09:00:00+25:00",
            r#"parsing time "2026-12-01T09:00:00+25:00": time zone offset hour out of range"#.into(),
        ),
        ("2026-12-01T09:00:00Zx", r#"parsing time "2026-12-01T09:00:00Zx": extra text: "x""#.into()),
    ] {
        assert_eq!(WallTime::parse(given.as_bytes()), Err(said), "{given}");
    }
}

#[test]
fn bytes_that_are_not_ascii_are_quoted_as_go_quotes_them() {
    let said = WallTime::parse("é\"\\".as_bytes()).unwrap_err();
    assert!(said.starts_with(r#"parsing time "\xc3\xa9\"\\" as "#), "{said}");
}

#[test]
fn days_and_dates_are_each_others_inverse() {
    for days in [-719_528, -1, 0, 1, 11_016, 19_000, 2_932_896] {
        let (year, month, day) = civil_from_days(days);
        assert_eq!(days_from_civil(year, month, day), days);
    }
    assert_eq!(civil_from_days(0), (1970, 1, 1));
    assert_eq!(civil_from_days(11_016), (2000, 2, 29));
}

#[test]
fn from_the_system_clock() {
    let after = UNIX_EPOCH + std::time::Duration::from_millis(1_700_000_000_250);
    assert_eq!(WallTime::from_system(after, 3600).unwrap().to_string(), "2023-11-14T23:13:20.25+01:00");
    let before = UNIX_EPOCH - std::time::Duration::from_millis(500);
    assert_eq!(WallTime::from_system(before, 0).unwrap().to_string(), "1969-12-31T23:59:59.5Z");
    assert!(WallTime::new(0, 1_000_000_000, 0).is_none());
    assert!(WallTime::new(0, 0, MAX_OFFSET_S + 1).is_none());
}

proptest! {
    #[test]
    fn what_is_written_is_read_back(
        unix_s in -62_000_000_000_i64..253_000_000_000,
        nanos in 0_u32..1_000_000_000,
        minutes in -1440_i32..=1440,
    ) {
        let time = WallTime::new(unix_s, nanos, minutes * 60).unwrap();
        let read = WallTime::parse(time.to_string().as_bytes()).unwrap();
        prop_assert_eq!(read, time);
        prop_assert_eq!(read.offset_seconds(), time.offset_seconds());
    }
}
