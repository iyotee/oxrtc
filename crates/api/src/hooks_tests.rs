#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::time::{Duration, Instant};

use super::*;

#[test]
fn a_url_is_shown_as_its_host_alone() {
    assert_eq!(host_only("https://hooks.slack.com/services/T000/B000/XXXXSECRET"), "https://hooks.slack.com/...");
    assert_eq!(host_only("https://ntfy.example:8443/topic?auth=abc#frag"), "https://ntfy.example:8443/...");
    assert_eq!(host_only("http://nvr.local:8080"), "http://nvr.local:8080");
    assert_eq!(host_only("http://user:pass@nvr.local/x"), "http://nvr.local/...");
    assert_eq!(host_only("http://a@b@nvr.local/x"), "http://nvr.local/...");
    assert_eq!(host_only("not a url with a TOKEN"), "(not a URL)");
}

#[test]
fn a_text_is_redacted_cut_and_free_of_control_characters() {
    assert_eq!(bounded("a\u{0}b\nc\u{1b}[31m", 100), "abc[31m");
    assert_eq!(bounded("abcdef", 3), "abc");
    let shown = bounded("failed: rtsp://admin:hunter2@cam/x", 100);
    assert!(!shown.contains("hunter2"), "{shown}");
}

#[test]
fn one_test_a_second_and_eight_at_once() {
    let pace = TestPace::new();
    let start = Instant::now();
    let first = pace.admit(start).unwrap();
    assert_eq!(pace.admit(start + Duration::from_millis(999)).unwrap_err(), Slow::Fast);
    // A refused test does not move the clock: the second is counted from the one made.
    let second = pace.admit(start + Duration::from_millis(1000)).unwrap();
    drop((first, second));
    let mut held = Vec::new();
    for n in 0..TEST_IN_FLIGHT - 2 {
        held.push(pace.admit(start + Duration::from_secs(2 + n as u64)).unwrap());
    }
    // Two permits were dropped and the others are held: six held, two free.
    let at = start + Duration::from_secs(20);
    held.push(pace.admit(at).unwrap());
    held.push(pace.admit(at + Duration::from_secs(1)).unwrap());
    assert_eq!(pace.admit(at + Duration::from_secs(2)).unwrap_err(), Slow::Busy);
    held.pop();
    assert!(pace.admit(at + Duration::from_secs(3)).is_ok(), "a finished test frees its place");
}
