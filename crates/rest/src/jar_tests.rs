#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::time::{Duration, SystemTime};

use super::*;

fn url(s: &str) -> Url {
    Url::parse(s).unwrap()
}

#[test]
fn a_plain_cookie_comes_back_to_the_same_host_and_path_only() {
    let mut jar = CookieJar::new();
    let now = SystemTime::now();
    jar.store(&url("https://api.example/v1/login"), "session=abc", now);
    assert_eq!(jar.header_for(&url("https://api.example/v1/devices"), now).as_deref(), Some("session=abc"));
    assert_eq!(jar.header_for(&url("https://other.example/v1/login"), now), None, "another host");
}

#[test]
fn a_domain_cookie_reaches_subdomains_but_never_an_unrelated_domain() {
    let mut jar = CookieJar::new();
    let now = SystemTime::now();
    jar.store(&url("https://api.example.com/"), "s=1; Domain=example.com", now);
    assert_eq!(jar.header_for(&url("https://other.example.com/x"), now).as_deref(), Some("s=1"));
    assert_eq!(jar.header_for(&url("https://notexample.com/x"), now), None);
    assert_eq!(jar.header_for(&url("https://example.com.evil.net/x"), now), None);
}

#[test]
fn a_domain_outside_the_setting_host_is_refused() {
    let mut jar = CookieJar::new();
    let now = SystemTime::now();
    jar.store(&url("https://api.example.com/"), "s=1; Domain=other.com", now);
    assert_eq!(jar.len(), 0, "a domain the host cannot set is ignored, not stored");
}

#[test]
fn a_path_restricted_cookie_never_reaches_a_sibling_path() {
    let mut jar = CookieJar::new();
    let now = SystemTime::now();
    jar.store(&url("https://api.example/account/login"), "s=1; Path=/account", now);
    assert_eq!(jar.header_for(&url("https://api.example/account/devices"), now).as_deref(), Some("s=1"));
    assert_eq!(jar.header_for(&url("https://api.example/other"), now), None);
    assert_eq!(jar.header_for(&url("https://api.example/accountant"), now), None, "a prefix is not a path segment");
}

#[test]
fn the_default_path_is_the_request_s_directory() {
    let mut jar = CookieJar::new();
    let now = SystemTime::now();
    jar.store(&url("https://api.example/v1/session/login"), "s=1", now);
    assert_eq!(jar.header_for(&url("https://api.example/v1/session/x"), now).as_deref(), Some("s=1"));
    assert_eq!(jar.header_for(&url("https://api.example/v1/x"), now), None);
}

#[test]
fn a_secure_cookie_never_crosses_to_plain_http() {
    let mut jar = CookieJar::new();
    let now = SystemTime::now();
    jar.store(&url("https://api.example/"), "s=1; Secure", now);
    assert_eq!(jar.header_for(&url("http://api.example/"), now), None);
    assert_eq!(jar.header_for(&url("https://api.example/"), now).as_deref(), Some("s=1"));
}

#[test]
fn max_age_expires_the_cookie_and_wins_over_an_expires_attribute() {
    let mut jar = CookieJar::new();
    let now = SystemTime::now();
    jar.store(&url("https://api.example/"), "s=1; Max-Age=1; Expires=Fri, 01 Jan 2100 00:00:00 GMT", now);
    assert_eq!(jar.header_for(&url("https://api.example/"), now).as_deref(), Some("s=1"));
    let later = now + Duration::from_secs(2);
    assert_eq!(jar.header_for(&url("https://api.example/"), later), None, "Max-Age, not the far Expires, applied");
}

#[test]
fn a_max_age_of_zero_removes_rather_than_stores() {
    let mut jar = CookieJar::new();
    let now = SystemTime::now();
    jar.store(&url("https://api.example/"), "s=1", now);
    jar.store(&url("https://api.example/"), "s=1; Max-Age=0", now);
    assert_eq!(jar.header_for(&url("https://api.example/"), now), None);
    assert_eq!(jar.len(), 0);
}

#[test]
fn an_unparsable_expires_is_ignored_and_the_cookie_lasts_the_process_like_a_session_cookie() {
    // RFC 6265 section 5.2.1: an attribute whose value fails to parse is
    // ignored, it does not drop the cookie.
    let mut jar = CookieJar::new();
    let now = SystemTime::now();
    jar.store(&url("https://api.example/"), "s=1; Expires=not-a-date", now);
    assert_eq!(jar.len(), 1);
    assert_eq!(
        jar.header_for(&url("https://api.example/"), now + Duration::from_secs(86_400 * 365)).as_deref(),
        Some("s=1")
    );
}

#[test]
fn a_valid_expires_with_no_max_age_is_honoured() {
    let mut jar = CookieJar::new();
    let now = SystemTime::now();
    let soon = httpdate::fmt_http_date(now + Duration::from_secs(5));
    jar.store(&url("https://api.example/"), &format!("s=1; Expires={soon}"), now);
    assert_eq!(jar.header_for(&url("https://api.example/"), now).as_deref(), Some("s=1"));
    assert_eq!(jar.header_for(&url("https://api.example/"), now + Duration::from_secs(10)), None);
}

#[test]
fn storing_the_same_name_domain_and_path_again_replaces_the_value() {
    let mut jar = CookieJar::new();
    let now = SystemTime::now();
    jar.store(&url("https://api.example/"), "s=1", now);
    jar.store(&url("https://api.example/"), "s=2", now);
    assert_eq!(jar.len(), 1);
    assert_eq!(jar.header_for(&url("https://api.example/"), now).as_deref(), Some("s=2"));
}

#[test]
fn the_jar_is_bounded_and_drops_the_oldest_first() {
    let mut jar = CookieJar::new();
    let now = SystemTime::now();
    for i in 0..MAX_COOKIES + 10 {
        jar.store(&url("https://api.example/"), &format!("c{i}=v"), now);
    }
    assert_eq!(jar.len(), MAX_COOKIES);
    assert_eq!(
        jar.header_for(&url("https://api.example/"), now).map(|h| h.contains("c0=")),
        Some(false),
        "the oldest is gone"
    );
    assert_eq!(
        jar.header_for(&url("https://api.example/"), now).map(|h| h.contains(&format!("c{}=", MAX_COOKIES + 9))),
        Some(true)
    );
}

#[test]
fn a_set_cookie_line_over_the_byte_bound_is_dropped_whole() {
    assert_eq!(parse(&format!("s={}", "a".repeat(MAX_COOKIE_BYTES))), None);
}

#[test]
fn a_line_with_no_name_or_no_equals_is_not_a_cookie() {
    assert_eq!(parse(""), None);
    assert_eq!(parse("justatoken"), None);
    assert_eq!(parse("=novalue"), None);
}

#[test]
fn unknown_attributes_and_httponly_and_samesite_are_read_past_without_error() {
    let parsed = parse("s=1; HttpOnly; SameSite=Strict; Partitioned; Domain=example.com").unwrap();
    assert_eq!(parsed.name, "s");
    assert_eq!(parsed.domain.as_deref(), Some("example.com"));
}

#[test]
fn a_quoted_value_has_its_quotes_removed() {
    assert_eq!(parse("s=\"quoted value\"").unwrap().value, "quoted value");
}
