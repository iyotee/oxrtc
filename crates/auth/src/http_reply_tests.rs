#![allow(clippy::expect_used, clippy::panic)]

use std::time::{Duration, UNIX_EPOCH};

use super::*;

/// 2026-01-01T00:00:00Z.
fn now() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_767_225_600)
}

fn allow() -> Verdict {
    Verdict::Allow { expires_at: None, user: None }
}

#[test]
fn a_2xx_with_nothing_to_say_allows() {
    for body in ["", "  \r\n", "null", "{}", "{\"x\":1}", "{\"expireAt\":null}"] {
        assert_eq!(read(200, body.as_bytes(), now()), allow(), "{body:?}");
    }
    assert_eq!(read(204, b"", now()), allow());
    assert_eq!(read(299, b"", now()), allow());
}

#[test]
fn a_future_expire_at_is_the_end_of_the_session() {
    let end = now() + Duration::from_secs(3600);
    for body in [
        r#"{"expireAt":"2026-01-01T01:00:00Z"}"#,
        r#"{"expireAt":"2026-01-01T03:00:00+02:00"}"#,
        r#"{"expireAt":"2026-01-01T01:00:00.000000000Z"}"#,
        r#"{"expireat":"2026-01-01T01:00:00Z"}"#,
        r#"{"ExpireAt":"2026-01-01T01:00:00Z","expireAt":"2026-06-01T00:00:00Z"}"#,
    ] {
        assert_eq!(read(200, body.as_bytes(), now()), Verdict::Allow { expires_at: Some(end), user: None }, "{body}");
    }
}

#[test]
fn a_past_or_present_expire_at_denies() {
    for body in [r#"{"expireAt":"2025-12-31T23:59:59Z"}"#, r#"{"expireAt":"2026-01-01T00:00:00Z"}"#] {
        assert_eq!(read(200, body.as_bytes(), now()), Verdict::Expired, "{body}");
    }
}

#[test]
fn a_body_that_cannot_be_read_denies_where_mediamtx_allows() {
    for body in [
        "OK",
        "true",
        "[]",
        "\"yes\"",
        "{",
        "{}{}",
        r#"{"expireAt":"nope"}"#,
        r#"{"expireAt":"2027-01-01"}"#,
        r#"{"expireAt":1900000000}"#,
        r#"{"expireAt":"2027-01-01T00:00:00Z","expireAt":"2028-01-01T00:00:00Z"}"#,
    ] {
        assert!(matches!(read(200, body.as_bytes(), now()), Verdict::Deny(_)), "{body}");
    }
    let long = format!("{{\"a\":\"{}\"}}", "x".repeat(MAX_REPLY_BYTES));
    assert!(matches!(read(200, long.as_bytes(), now()), Verdict::Deny(_)));
}

#[test]
fn the_user_of_an_answer_is_taken_clean_and_bounded() {
    let Verdict::Allow { user, .. } = read(200, br#"{"user":"al\nice\u001b[1m"}"#, now()) else { panic!("allow") };
    assert_eq!(user.as_deref(), Some("alice[1m"));
    let body = format!("{{\"user\":\"{}\"}}", "n".repeat(500));
    let Verdict::Allow { user, .. } = read(200, body.as_bytes(), now()) else { panic!("allow") };
    assert_eq!(user.map(|u| u.len()), Some(MAX_REPLY_USER));
    for body in [r#"{"user":""}"#, r#"{"user":7}"#] {
        assert_eq!(read(200, body.as_bytes(), now()), allow(), "{body}");
    }
}

#[test]
fn other_statuses_deny_and_5xx_is_unavailable() {
    for status in [100, 301, 302, 304, 400, 401, 403, 404, 429, 600] {
        assert_eq!(read(status, b"", now()), Verdict::Deny("status"), "{status}");
    }
    for status in [500, 502, 503, 599] {
        assert_eq!(read(status, b"", now()), Verdict::Unavailable, "{status}");
    }
}

#[test]
fn an_excerpt_is_one_bounded_line_and_never_repeats_a_credential() {
    assert_eq!(excerpt(b" no such\r\nuser\x1b ", ["pw"].into_iter()), "no such  user ");
    assert!(excerpt("é".repeat(400).as_bytes(), [""].into_iter()).len() <= EXCERPT_BYTES);
    let echoed = br#"{"error":"bad","password":"s3cr\"et"}"#;
    assert!(!excerpt(echoed, ["s3cr\"et"].into_iter()).contains("s3cr"));
    let late = format!("{}hunter2", "x".repeat(1000));
    assert!(excerpt(late.as_bytes(), ["hunter2"].into_iter()).starts_with("(the body repeats"));
}
