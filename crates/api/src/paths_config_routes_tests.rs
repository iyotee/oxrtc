use std::net::{IpAddr, Ipv4Addr};
use std::time::{Duration, Instant};

use super::*;

#[test]
fn an_address_may_change_twenty_times_a_minute_and_the_next_minute_is_a_new_window() {
    let changes = Changes::new();
    let now = Instant::now();
    let one = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1));
    let other = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 2));
    for _ in 0..CHANGES_PER_MINUTE {
        assert!(changes.allow(one, now));
    }
    assert!(!changes.allow(one, now), "the twenty-first change is refused");
    assert!(changes.allow(other, now), "another address has its own count");
    assert!(changes.allow(one, now + Duration::from_secs(61)), "a minute later it is counted again");
}

#[test]
fn only_application_json_is_a_json_body() {
    let mut headers = HeaderMap::new();
    assert!(!is_json(&headers));
    for (value, json) in [
        ("application/json", true),
        ("Application/JSON; charset=utf-8", true),
        ("text/plain", false),
        ("application/x-www-form-urlencoded", false),
        ("application/jsonp", false),
    ] {
        headers.insert(header::CONTENT_TYPE, value.parse().unwrap_or_else(|_| panic!("{value}")));
        assert_eq!(is_json(&headers), json, "{value}");
    }
}
