#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use super::*;

fn record(n: u64) -> DeliveryRecord {
    DeliveryRecord {
        id: format!("id{n}"),
        event: "reader.started".into(),
        stream: Some("cam".into()),
        seq: n,
        time_ms: n,
        attempts: 0,
        outcome: "pending",
        status: None,
        error_class: None,
        latency_ms: None,
        excerpt: None,
    }
}

fn update(status: Option<u16>, class: Option<&str>, latency_ms: u64) -> AttemptUpdate {
    AttemptUpdate { status, error_class: class.map(str::to_owned), latency_ms, excerpt: Some("body".into()) }
}

#[test]
fn an_attempt_updates_the_counters_the_last_fields_and_the_record() {
    let stats = EndpointStats::default();
    stats.queued(record(1));
    stats.attempt("id1", Outcome::Retried, &update(Some(503), Some("status_503"), 40), 1000);
    stats.attempt("id1", Outcome::Delivered, &update(Some(200), None, 10), 2000);
    let snap = stats.snapshot();
    assert_eq!(snap.outcomes, [1, 1, 0]);
    assert_eq!((snap.last_success_ms, snap.last_failure_ms, snap.last_status), (Some(2000), Some(1000), Some(200)));
    assert_eq!(snap.last_error_class, None);
    let ring = stats.deliveries(10);
    assert_eq!(
        (ring[0].attempts, ring[0].outcome, ring[0].status, ring[0].latency_ms),
        (2, "delivered", Some(200), Some(10))
    );
}

#[test]
fn the_ring_keeps_the_last_200_newest_first() {
    let stats = EndpointStats::default();
    for n in 1..=250 {
        stats.queued(record(n));
    }
    let all = stats.deliveries(1000);
    assert_eq!((all.len(), all[0].seq, all[199].seq), (200, 250, 51));
    assert_eq!(stats.deliveries(3).len(), 3);
    assert_eq!(stats.snapshot().events, 250);
}

#[test]
fn drops_are_counted_by_reason_and_marked_in_the_ring() {
    let stats = EndpointStats::default();
    stats.queued(record(1));
    stats.dropped(DropReason::Full, 2);
    stats.dropped(DropReason::Rate, 1);
    stats.mark_dropped("id1", DropReason::Expired);
    assert_eq!(stats.snapshot().drops, [2, 0, 0, 1, 0]);
    assert_eq!(stats.deliveries(1)[0].outcome, "expired");
}

#[test]
fn the_percentiles_follow_the_last_latencies() {
    let stats = EndpointStats::default();
    for latency in 1..=100 {
        stats.attempt("none", Outcome::Delivered, &update(Some(200), None, latency), 1);
    }
    let snap = stats.snapshot();
    assert_eq!((snap.latency_p50_ms, snap.latency_p99_ms), (Some(51), Some(100)));
    assert_eq!(EndpointStats::default().snapshot().latency_p50_ms, None);
}

#[test]
fn suspect_transitions_are_counted_once_per_entry() {
    let stats = EndpointStats::default();
    stats.suspect(true);
    stats.suspect(true);
    stats.suspect(false);
    stats.suspect(true);
    let snap = stats.snapshot();
    assert_eq!((snap.suspect, snap.suspect_transitions), (true, 2));
}
