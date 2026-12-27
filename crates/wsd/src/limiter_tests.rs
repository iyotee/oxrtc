#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;

fn ip(n: u8) -> IpAddr {
    IpAddr::from([192, 168, 1, n])
}

#[test]
fn a_source_gets_two_answers_a_second() {
    let mut l = RateLimiter::new(Limits::default());
    let t0 = Instant::now();
    assert_eq!(l.admit(ip(1), t0), Verdict::Allow);
    assert_eq!(l.admit(ip(1), t0), Verdict::Allow);
    assert_eq!(l.admit(ip(1), t0), Verdict::Source);
    assert_eq!(l.admit(ip(1), t0 + Duration::from_millis(999)), Verdict::Source);
    assert_eq!(l.admit(ip(1), t0 + Duration::from_millis(1000)), Verdict::Allow);
}

#[test]
fn a_source_gets_ten_answers_a_minute() {
    let mut l = RateLimiter::new(Limits::default());
    let t0 = Instant::now();
    for i in 0..10u64 {
        assert_eq!(l.admit(ip(1), t0 + Duration::from_secs(i * 5)), Verdict::Allow, "answer {i}");
    }
    assert_eq!(l.admit(ip(1), t0 + Duration::from_secs(51)), Verdict::Source);
    assert_eq!(l.admit(ip(1), t0 + Duration::from_secs(60)), Verdict::Allow, "the first one aged out");
}

#[test]
fn another_source_is_not_slowed_by_the_first() {
    let mut l = RateLimiter::new(Limits::default());
    let t0 = Instant::now();
    for _ in 0..5 {
        l.admit(ip(1), t0);
    }
    assert_eq!(l.admit(ip(2), t0), Verdict::Allow);
}

#[test]
fn everyone_together_gets_fifty_a_second() {
    let mut l = RateLimiter::new(Limits::default());
    let t0 = Instant::now();
    for n in 0..50u8 {
        assert_eq!(l.admit(ip(n), t0), Verdict::Allow, "source {n}");
    }
    assert_eq!(l.admit(ip(200), t0), Verdict::Global);
    assert_eq!(l.admit(ip(200), t0 + SECOND), Verdict::Allow);
}

#[test]
fn a_refusal_costs_the_source_nothing_more() {
    let mut l = RateLimiter::new(Limits::default());
    let t0 = Instant::now();
    l.admit(ip(1), t0);
    l.admit(ip(1), t0);
    for _ in 0..1000 {
        assert_eq!(l.admit(ip(1), t0 + Duration::from_millis(500)), Verdict::Source);
    }
    assert_eq!(l.admit(ip(1), t0 + SECOND), Verdict::Allow, "a flood did not extend its own ban");
}

#[test]
fn the_table_of_sources_is_bounded() {
    let limits = Limits { max_sources: 8, global_per_second: 10_000, ..Limits::default() };
    let mut l = RateLimiter::new(limits);
    let t0 = Instant::now();
    for n in 0..8u8 {
        assert_eq!(l.admit(ip(n), t0), Verdict::Allow);
    }
    assert_eq!(l.admit(ip(100), t0), Verdict::Global, "a ninth source while all eight are fresh");
    assert_eq!(l.tracked(), 8);
    assert_eq!(l.admit(ip(100), t0 + Duration::from_secs(61)), Verdict::Allow, "the stale ones were swept");
    assert!(l.tracked() <= 8);
}

#[test]
fn a_repeated_message_id_is_seen_once_per_source() {
    let mut r = Recent::default();
    let t0 = Instant::now();
    assert!(!r.repeated(ip(1), "urn:uuid:a", t0));
    assert!(r.repeated(ip(1), "urn:uuid:a", t0 + Duration::from_millis(300)));
    assert!(!r.repeated(ip(2), "urn:uuid:a", t0), "another source may use the same id");
    assert!(!r.repeated(ip(1), "urn:uuid:b", t0));
    assert!(!r.repeated(ip(1), "urn:uuid:a", t0 + Duration::from_secs(11)), "forgotten after ten seconds");
}

#[test]
fn the_memory_of_message_ids_is_bounded() {
    let mut r = Recent::default();
    let t0 = Instant::now();
    for n in 0..1000 {
        r.repeated(ip(1), &format!("id{n}"), t0);
    }
    assert!(r.seen.len() <= 256);
    assert!(!r.repeated(ip(1), "id0", t0), "the oldest was forgotten");
}
