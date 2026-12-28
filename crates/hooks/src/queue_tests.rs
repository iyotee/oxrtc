#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use serde_json::json;

use super::*;
use crate::event::EventFactory;
use crate::kind::EventKind;

fn event(factory: &EventFactory, stream: &str) -> Arc<HookEvent> {
    Arc::new(factory.make(EventKind::ReaderStarted, Some(stream), json!({})))
}

fn groups() -> Arc<Vec<String>> {
    Arc::new(Vec::new())
}

fn queue(cap: usize, on_full: OnFull, ordered: bool) -> Queue {
    Queue::new(cap, on_full, ordered, Duration::from_secs(300))
}

#[tokio::test(start_paused = true)]
async fn events_come_out_in_order_and_leave_when_completed() {
    let f = EventFactory::new();
    let mut q = queue(8, OnFull::DropOldest, true);
    let now = Instant::now();
    for _ in 0..3 {
        assert!(matches!(q.push(event(&f, "a"), groups(), now), Pushed::Queued));
    }
    let first = q.claim(now, 10, false);
    assert_eq!(first.len(), 1, "one stream is delivered one event at a time");
    assert_eq!(first[0].queued.event.seq, 1);
    assert!(q.claim(now, 10, false).is_empty());
    q.complete(first[0].token);
    let next = q.claim(now, 10, false);
    assert_eq!(next[0].queued.event.seq, 2);
}

#[tokio::test(start_paused = true)]
async fn streams_go_in_parallel_up_to_the_limit() {
    let f = EventFactory::new();
    let mut q = queue(8, OnFull::DropOldest, true);
    let now = Instant::now();
    for stream in ["a", "b", "c", "a"] {
        q.push(event(&f, stream), groups(), now);
    }
    let claimed = q.claim(now, 2, false);
    let streams: Vec<_> = claimed.iter().map(|c| c.queued.event.stream.clone().unwrap()).collect();
    assert_eq!(streams, ["a", "b"]);
    assert_eq!(q.in_flight(), 2);
}

#[tokio::test(start_paused = true)]
async fn the_head_is_retried_while_its_successors_wait() {
    let f = EventFactory::new();
    let mut q = queue(8, OnFull::DropOldest, true);
    let now = Instant::now();
    q.push(event(&f, "a"), groups(), now);
    q.push(event(&f, "a"), groups(), now);
    q.push(event(&f, "b"), groups(), now);
    let head = q.claim(now, 1, false).remove(0);
    assert_eq!(q.fail(head.token, now + Duration::from_secs(5)), Some(1));
    // b goes; the second a does not, whatever the limit.
    let claimed = q.claim(now, 10, false);
    assert_eq!(claimed.len(), 1);
    assert_eq!(claimed[0].queued.event.stream.as_deref(), Some("b"));
    assert!(q.claim(now + Duration::from_secs(4), 10, false).is_empty());
    assert_eq!(q.next_wake(now), Some(now + Duration::from_secs(5)));
    let retried = q.claim(now + Duration::from_secs(5), 10, false);
    assert_eq!((retried[0].queued.event.seq, retried[0].queued.failed), (1, 1));
}

#[tokio::test(start_paused = true)]
async fn unordered_lifts_the_order_of_a_stream() {
    let f = EventFactory::new();
    let mut q = queue(8, OnFull::DropOldest, false);
    let now = Instant::now();
    for _ in 0..3 {
        q.push(event(&f, "a"), groups(), now);
    }
    assert_eq!(q.claim(now, 10, false).len(), 3);
}

#[tokio::test(start_paused = true)]
async fn a_full_queue_drops_the_oldest_waiting_event_or_the_new_one() {
    let f = EventFactory::new();
    let now = Instant::now();
    let mut q = queue(3, OnFull::DropOldest, true);
    for _ in 0..3 {
        q.push(event(&f, "a"), groups(), now);
    }
    let inflight = q.claim(now, 1, false).remove(0);
    // The oldest is in flight: the oldest waiting one (seq 2) goes.
    match q.push(event(&f, "a"), groups(), now) {
        Pushed::DroppedOldest(gone) => assert_eq!(gone.seq, 2),
        other => panic!("{other:?}"),
    }
    assert_eq!(q.len(), 3);
    q.complete(inflight.token);
    let mut q = queue(2, OnFull::DropNew, true);
    q.push(event(&f, "a"), groups(), now);
    q.push(event(&f, "a"), groups(), now);
    assert!(matches!(q.push(event(&f, "a"), groups(), now), Pushed::Rejected));
    assert_eq!(q.len(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_queue_of_events_all_in_flight_rejects_rather_than_drops_one_being_sent() {
    let f = EventFactory::new();
    let now = Instant::now();
    let mut q = queue(2, OnFull::DropOldest, false);
    q.push(event(&f, "a"), groups(), now);
    q.push(event(&f, "b"), groups(), now);
    assert_eq!(q.claim(now, 10, false).len(), 2);
    assert!(matches!(q.push(event(&f, "c"), groups(), now), Pushed::Rejected));
}

#[tokio::test(start_paused = true)]
async fn an_event_older_than_the_window_expires_with_the_paused_clock() {
    let f = EventFactory::new();
    let mut q = Queue::new(8, OnFull::DropOldest, true, Duration::from_secs(300));
    let now = Instant::now();
    q.push(event(&f, "a"), groups(), now);
    q.push(event(&f, "a"), groups(), now + Duration::from_secs(200));
    assert!(q.expire(now + Duration::from_secs(300)).is_empty());
    let gone = q.expire(now + Duration::from_secs(301));
    assert_eq!(gone.len(), 1);
    assert_eq!(gone[0].seq, 1);
    assert_eq!(q.len(), 1);
    tokio::time::advance(Duration::from_secs(501)).await;
    assert_eq!(q.expire(Instant::now()).len(), 1);
}

#[tokio::test(start_paused = true)]
async fn clear_counts_the_waiting_and_the_flying() {
    let f = EventFactory::new();
    let now = Instant::now();
    let mut q = queue(8, OnFull::DropOldest, true);
    for stream in ["a", "b", "c"] {
        q.push(event(&f, stream), groups(), now);
    }
    q.claim(now, 1, false);
    assert_eq!(q.clear(), (2, 1));
    assert!(q.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_batch_may_hold_consecutive_events_of_one_stream_in_order() {
    let f = EventFactory::new();
    let now = Instant::now();
    let mut q = queue(8, OnFull::DropOldest, true);
    for stream in ["a", "a", "b", "a"] {
        q.push(event(&f, stream), groups(), now);
    }
    let batch = q.claim(now, 3, true);
    let seqs: Vec<u64> = batch.iter().map(|c| c.queued.event.seq).collect();
    assert_eq!(seqs, [1, 2, 3]);
    // The rest of stream a waits for the batch to finish.
    assert!(q.claim(now, 3, true).is_empty());
}
