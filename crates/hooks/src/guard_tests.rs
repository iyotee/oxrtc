#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use super::*;

#[test]
fn the_bucket_allows_a_burst_then_the_rate() {
    let start = Instant::now();
    let mut bucket = TokenBucket::new(50, 100, start);
    assert_eq!((0..150).filter(|_| bucket.take(start)).count(), 100);
    // 100 ms later: 5 tokens.
    let later = start + Duration::from_millis(100);
    assert_eq!((0..20).filter(|_| bucket.take(later)).count(), 5);
    // A long idle never gives more than the burst.
    let much_later = later + Duration::from_secs(3600);
    assert_eq!((0..500).filter(|_| bucket.take(much_later)).count(), 100);
}

#[test]
fn five_failures_in_a_row_make_an_endpoint_suspect_and_a_success_ends_it() {
    let now = Instant::now();
    let mut breaker = Breaker::new();
    for _ in 0..4 {
        assert_eq!(breaker.failure(now), None);
    }
    assert!(!breaker.is_suspect());
    assert_eq!(breaker.allowance(now, 4, 1), 3);
    assert_eq!(breaker.failure(now), Some(Transition::Suspect));
    assert!(breaker.is_suspect());
    assert_eq!(breaker.success(), Some(Transition::Recovered));
    assert_eq!(breaker.success(), None);
    assert_eq!(breaker.allowance(now, 4, 0), 4);
}

#[test]
fn a_success_resets_the_count() {
    let now = Instant::now();
    let mut breaker = Breaker::new();
    for _ in 0..4 {
        breaker.failure(now);
    }
    breaker.success();
    for _ in 0..4 {
        breaker.failure(now);
    }
    assert!(!breaker.is_suspect());
}

#[test]
fn a_suspect_endpoint_is_probed_one_request_at_a_time_with_a_doubling_spacing() {
    let t0 = Instant::now();
    let mut breaker = Breaker::new();
    for _ in 0..5 {
        breaker.failure(t0);
    }
    assert_eq!(breaker.allowance(t0, 4, 0), 0, "the first probe waits a second");
    let mut at = t0;
    let mut spacings = Vec::new();
    for _ in 0..8 {
        let probe = breaker.next_probe().unwrap();
        spacings.push(probe - at);
        at = probe;
        assert_eq!(breaker.allowance(at, 4, 0), 1);
        breaker.started();
        assert_eq!(breaker.allowance(at, 4, 0), 0, "one at a time");
        breaker.failure(at);
    }
    let seconds: Vec<u64> = spacings.iter().map(Duration::as_secs).collect();
    assert_eq!(seconds, [1, 2, 4, 8, 16, 32, 60, 60]);
}
