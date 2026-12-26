#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use super::*;

const T: i64 = 1_796_120_130; // 2026-12-01T10:15:30Z, computed with Python's calendar.timegm

#[test]
fn civil_dates_match_known_unix_times() {
    for (y, mo, d, h, mi, s, want) in [
        (2026, 12, 1, 10, 15, 30, T),
        (2000, 2, 29, 23, 59, 59, 951_868_799),
        (1970, 1, 1, 0, 0, 0, 0),
        (1969, 12, 31, 23, 59, 59, -1),
        (2038, 1, 19, 3, 14, 8, 2_147_483_648),
        (2100, 3, 1, 0, 0, 0, 4_107_542_400),
    ] {
        let dt = DateTime { year: y, month: mo, day: d, hour: h, minute: mi, second: s };
        assert_eq!(dt.unix_as_utc(), Some(want), "{y}-{mo}-{d}");
        assert_eq!(format_utc(want), format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z"));
    }
}

#[test]
fn an_impossible_date_is_none() {
    let ok = DateTime { year: 2026, month: 12, day: 1, hour: 0, minute: 0, second: 0 };
    assert!(ok.unix_as_utc().is_some());
    for bad in [
        DateTime { month: 13, ..ok },
        DateTime { month: 0, ..ok },
        DateTime { day: 0, ..ok },
        DateTime { month: 2, day: 30, ..ok },
        DateTime { year: 2100, month: 2, day: 29, ..ok },
        DateTime { hour: 24, ..ok },
        DateTime { minute: 60, ..ok },
        DateTime { second: 60, ..ok },
    ] {
        assert_eq!(bad.unix_as_utc(), None, "{bad:?}");
    }
}

#[test]
fn format_then_parse_round_trips_across_the_range() {
    for t in [-86_400 * 365 * 30, -1, 0, 1, T, 4_107_542_400, 253_402_300_799] {
        assert_eq!(parse_xs_datetime(&format_utc(t)), Some(t));
    }
}

#[test]
fn xs_datetime_forms_cameras_send() {
    assert_eq!(parse_xs_datetime("2026-12-01T10:15:30Z"), Some(T));
    assert_eq!(parse_xs_datetime("2026-12-01T10:15:30"), Some(T));
    assert_eq!(parse_xs_datetime("  2026-12-01T10:15:30.123456789Z \n"), Some(T));
    assert_eq!(parse_xs_datetime("2026-12-01T11:15:30+01:00"), Some(T));
    assert_eq!(parse_xs_datetime("2026-12-01T05:15:30-05:00"), Some(T));
    assert_eq!(parse_xs_datetime("2026-12-01t10:15:30z"), Some(T));
}

#[test]
fn xs_datetime_garbage_is_none() {
    for bad in [
        "",
        "2026-12-01",
        "2026-12-01T10:15",
        "2026-13-01T10:15:30Z",
        "26-12-01T10:15:30Z",
        "2026-12-01T10:15:30.Z",
        "2026-12-01T10:15:30+25:00",
        "2026-12-01T10:15:30+0100",
        "2026-12-01T10:15:30ZZ",
        "2026-12-01T10:15:3x",
        "2026-12-01T10:15:30\u{e9}",
    ] {
        assert_eq!(parse_xs_datetime(bad), None, "{bad:?}");
    }
    assert_eq!(
        parse_xs_datetime(&format!("2026-12-01T10:15:30{}", " ".repeat(80))),
        Some(T),
        "trimmed before the length bound"
    );
    assert_eq!(parse_xs_datetime(&format!("2026-12-01T10:15:30.{}Z", "1".repeat(80))), None, "over the length bound");
}

#[test]
fn posix_tz_signs_follow_posix_not_the_text() {
    let h = 3600;
    assert_eq!(parse_posix_tz("CST-8", false), Some(8 * h));
    assert_eq!(parse_posix_tz("CST-8:00:00", false), Some(8 * h));
    assert_eq!(parse_posix_tz("GMT+01:00", false), Some(-h));
    assert_eq!(parse_posix_tz("GMT-05:30", false), Some(5 * h + 1800));
    assert_eq!(parse_posix_tz("UTC", false), Some(0));
    assert_eq!(parse_posix_tz("<+03>-3", false), Some(3 * h));
    assert_eq!(parse_posix_tz("EST5EDT,M3.2.0,M11.1.0", false), Some(-5 * h));
    assert_eq!(parse_posix_tz("EST5EDT,M3.2.0,M11.1.0", true), Some(-4 * h));
    assert_eq!(parse_posix_tz("CET-1CEST-2,M3.5.0,M10.5.0/3", true), Some(2 * h));
    assert_eq!(parse_posix_tz("CET-1CEST", true), Some(2 * h), "no DST offset: one hour more");
}

#[test]
fn posix_tz_garbage_is_none() {
    for bad in ["", "8", "CST-", "CST-99", "CST-8:99", "AB-1", "CST-8\u{e9}", "<unterminated-1"] {
        assert_eq!(parse_posix_tz(bad, false), None, "{bad:?}");
    }
}

#[test]
fn posix_tz_writer_matches_go2rtc_forms_and_reads_back() {
    assert_eq!(posix_tz(8 * 3600), "GMT-08:00");
    assert_eq!(posix_tz(-5 * 3600), "GMT+05:00");
    assert_eq!(posix_tz(5 * 3600 + 1800), "GMT-05:30");
    assert_eq!(posix_tz(0), "GMT+00:00");
    for east in [-12 * 3600, -3 * 3600 - 1800, 0, 3600, 5 * 3600 + 2700, 14 * 3600] {
        assert_eq!(parse_posix_tz(&posix_tz(east), false), Some(east), "{east}");
    }
}

#[test]
fn a_clock_from_an_exchange_is_taken_at_the_midpoint() {
    // The device said 10:15:30 (so it was 10:15:30.5 on average); the exchange took 400 ms
    // around local 10:15:30.2 -> the device is 0.3 s ahead: rounds to 0.
    let local_ms = T * 1000;
    let c = DeviceClock::from_exchange(T, local_ms, local_ms + 400);
    assert_eq!(c.offset_secs(), 0);
    // A device 10 minutes ahead, an exchange of 1 s, either order of the two times.
    let ahead = DeviceClock::from_exchange(T + 600, local_ms, local_ms + 1000);
    assert_eq!(ahead.offset_secs(), 600);
    assert_eq!(DeviceClock::from_exchange(T + 600, local_ms + 1000, local_ms), ahead);
    // A device in 1970 (never set).
    let epoch = DeviceClock::from_exchange(0, local_ms, local_ms + 20);
    assert_eq!(epoch.offset_secs(), -T);
    assert_eq!(epoch.device_time(T), 0);
    assert_eq!(DeviceClock::ZERO.device_time(T), T);
    assert_eq!(DeviceClock::new(i64::MAX).device_time(1), i64::MAX, "saturates");
}

fn answer(body: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<SOAP-ENV:Envelope xmlns:SOAP-ENV="http://www.w3.org/2003/05/soap-envelope"
    xmlns:tds="http://www.onvif.org/ver10/device/wsdl" xmlns:tt="http://www.onvif.org/ver10/schema">
  <SOAP-ENV:Body><tds:GetSystemDateAndTimeResponse>{body}</tds:GetSystemDateAndTimeResponse></SOAP-ENV:Body>
</SOAP-ENV:Envelope>"#
    )
}

const FULL: &str = r#"<tds:SystemDateAndTime>
  <tt:DateTimeType>NTP</tt:DateTimeType><tt:DaylightSavings>false</tt:DaylightSavings>
  <tt:TimeZone><tt:TZ>CST-8</tt:TZ></tt:TimeZone>
  <tt:UTCDateTime><tt:Time><tt:Hour>10</tt:Hour><tt:Minute>15</tt:Minute><tt:Second>30</tt:Second></tt:Time>
    <tt:Date><tt:Year>2026</tt:Year><tt:Month>12</tt:Month><tt:Day>1</tt:Day></tt:Date></tt:UTCDateTime>
  <tt:LocalDateTime><tt:Time><tt:Hour>18</tt:Hour><tt:Minute>15</tt:Minute><tt:Second>30</tt:Second></tt:Time>
    <tt:Date><tt:Year>2026</tt:Year><tt:Month>12</tt:Month><tt:Day>1</tt:Day></tt:Date></tt:LocalDateTime>
</tds:SystemDateAndTime>"#;

#[test]
fn a_full_answer_gives_utc_and_the_other_fields() {
    let sdt = SystemDateTime::parse(answer(FULL).as_bytes(), Limits::DEFAULT).expect("parses");
    assert_eq!(sdt.date_time_type.as_deref(), Some("NTP"));
    assert!(!sdt.daylight_savings);
    assert_eq!(sdt.tz.as_deref(), Some("CST-8"));
    assert_eq!(sdt.device_utc(), Some(T));
    assert_eq!(sdt.clock(T * 1000, T * 1000 + 100).expect("clock").offset_secs(), 0);
}

#[test]
fn a_missing_utc_falls_back_to_local_time_and_its_zone() {
    let local_only = FULL.replace("UTCDateTime", "Ignored");
    let sdt = SystemDateTime::parse(answer(&local_only).as_bytes(), Limits::DEFAULT).expect("parses");
    assert!(sdt.utc.is_none());
    assert_eq!(sdt.device_utc(), Some(T), "18:15:30 at CST-8 is 10:15:30 UTC");
    let no_zone = local_only.replace("<tt:TimeZone><tt:TZ>CST-8</tt:TZ></tt:TimeZone>", "");
    let sdt = SystemDateTime::parse(answer(&no_zone).as_bytes(), Limits::DEFAULT).expect("parses");
    assert_eq!(sdt.device_utc(), Some(T + 8 * 3600), "no zone: local read as UTC");
}

#[test]
fn summer_time_moves_the_local_fallback() {
    let doc = FULL
        .replace("UTCDateTime", "Ignored")
        .replace("CST-8", "CET-1CEST,M3.5.0,M10.5.0/3")
        .replace("<tt:DaylightSavings>false", "<tt:DaylightSavings>true")
        .replace("<tt:Hour>18", "<tt:Hour>12");
    let sdt = SystemDateTime::parse(answer(&doc).as_bytes(), Limits::DEFAULT).expect("parses");
    assert!(sdt.daylight_savings);
    assert_eq!(sdt.device_utc(), Some(T), "12:15:30 at UTC+2 is 10:15:30 UTC");
}

#[test]
fn a_device_with_no_time_yet_gives_no_clock() {
    let zeros = FULL
        .replace("<tt:Year>2026", "<tt:Year>0")
        .replace("<tt:Month>12", "<tt:Month>0")
        .replace("<tt:Day>1<", "<tt:Day>0<");
    let sdt = SystemDateTime::parse(answer(&zeros).as_bytes(), Limits::DEFAULT).expect("parses");
    assert!(sdt.utc.is_none() && sdt.local.is_none());
    assert_eq!(sdt.device_utc(), None);
    assert!(sdt.clock(0, 1).is_none());
    let empty = SystemDateTime::parse(answer("").as_bytes(), Limits::DEFAULT).expect("parses");
    assert_eq!(empty, SystemDateTime::default());
}

#[test]
fn the_prefix_and_even_the_namespace_of_the_children_do_not_matter() {
    let doc = answer(FULL)
        .replace("tt:", "ns9:")
        .replace("xmlns:tt=\"http://www.onvif.org/ver10/schema\"", "xmlns:ns9=\"urn:x\"");
    let sdt = SystemDateTime::parse(doc.as_bytes(), Limits::DEFAULT).expect("parses");
    assert_eq!(sdt.device_utc(), Some(T));
}

#[test]
fn an_unreadable_zone_with_local_time_reads_as_utc_rather_than_failing() {
    let doc = FULL.replace("UTCDateTime", "Ignored").replace("CST-8", "garbage!");
    let sdt = SystemDateTime::parse(answer(&doc).as_bytes(), Limits::DEFAULT).expect("parses");
    assert_eq!(sdt.device_utc(), Some(T + 8 * 3600));
}

#[test]
fn a_date_time_made_from_unix_seconds_reads_back_to_the_same_second() {
    for unix in [T, 0, 951_868_799, 4_102_444_799, -1, -86_400] {
        let d = DateTime::from_unix(unix);
        assert_eq!(d.unix_as_utc(), Some(unix), "{d:?}");
    }
    let d = DateTime::from_unix(T);
    assert_eq!((d.year, d.month, d.day, d.hour, d.minute, d.second), (2026, 12, 1, 10, 15, 30));
}
