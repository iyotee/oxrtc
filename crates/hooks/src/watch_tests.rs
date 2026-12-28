#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use super::*;
use crate::event::EventFactory;

fn cfg() -> WatchConfig {
    WatchConfig { keepalive_seconds: 0, unwatched_seconds: 0, source_failed_after: 3 }
}

fn ev(f: &EventFactory, kind: EventKind, stream: &str, data: Value) -> HookEvent {
    f.make(kind, Some(stream), data)
}

fn state(f: &EventFactory, stream: &str, state: &str, attempt: u64) -> HookEvent {
    ev(
        f,
        EventKind::SourceState,
        stream,
        json!({"state": state, "attempt": attempt, "source_id": "s1", "source_type": "rtsp", "error": "refused"}),
    )
}

#[tokio::test(start_paused = true)]
async fn a_source_that_fails_n_times_in_a_row_fails_once_and_recovers_once() {
    let (f, now) = (EventFactory::new(), Instant::now());
    let mut o = Observer::new(cfg(), now);
    assert!(o.observe(&state(&f, "cam", "retrying", 1), now).is_empty());
    assert!(o.observe(&state(&f, "cam", "retrying", 2), now).is_empty());
    let failed = o.observe(&state(&f, "cam", "retrying", 3), now);
    assert_eq!((failed.len(), failed[0].kind), (1, EventKind::SourceFailed));
    assert_eq!(failed[0].data["failures"], 3);
    assert!(o.observe(&state(&f, "cam", "retrying", 4), now).is_empty(), "told once");
    let back = o.observe(&state(&f, "cam", "running", 0), now);
    assert_eq!((back.len(), back[0].kind), (1, EventKind::SourceRecovered));
    assert!(o.observe(&state(&f, "cam", "running", 0), now).is_empty());
    // And it can fail again.
    for n in 1..=3 {
        o.observe(&state(&f, "cam", "retrying", n), now);
    }
    assert_eq!(o.observe(&state(&f, "cam", "running", 0), now).len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_failure_before_the_threshold_that_recovers_says_nothing() {
    let (f, now) = (EventFactory::new(), Instant::now());
    let mut o = Observer::new(cfg(), now);
    o.observe(&state(&f, "cam", "retrying", 1), now);
    assert!(o.observe(&state(&f, "cam", "running", 0), now).is_empty());
}

#[tokio::test(start_paused = true)]
async fn the_failed_state_is_a_failure_at_once() {
    let (f, now) = (EventFactory::new(), Instant::now());
    let mut o = Observer::new(cfg(), now);
    assert_eq!(o.observe(&state(&f, "cam", "failed", 1), now)[0].kind, EventKind::SourceFailed);
}

#[tokio::test(start_paused = true)]
async fn a_stream_nobody_reads_is_unwatched_once_and_a_reader_resets_it() {
    let (f, t0) = (EventFactory::new(), Instant::now());
    let mut o = Observer::new(WatchConfig { unwatched_seconds: 30, ..cfg() }, t0);
    o.observe(&ev(&f, EventKind::StreamCreated, "cam", json!({})), t0);
    assert!(o.tick(t0 + Duration::from_secs(29)).is_empty());
    let due = o.tick(t0 + Duration::from_secs(30));
    assert_eq!((due.len(), due[0].kind, due[0].stream.as_deref()), (1, EventKind::StreamUnwatched, Some("cam")));
    assert!(o.tick(t0 + Duration::from_secs(90)).is_empty(), "told once");
    let t1 = t0 + Duration::from_secs(100);
    o.observe(&ev(&f, EventKind::ReaderStarted, "cam", json!({})), t1);
    assert!(o.tick(t1 + Duration::from_secs(500)).is_empty(), "a reader is there");
    let t2 = t1 + Duration::from_secs(600);
    o.observe(&ev(&f, EventKind::ReaderStopped, "cam", json!({})), t2);
    assert!(o.tick(t2 + Duration::from_secs(29)).is_empty());
    assert_eq!(o.tick(t2 + Duration::from_secs(30)).len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_removed_stream_is_forgotten_and_two_readers_need_two_stops() {
    let (f, t0) = (EventFactory::new(), Instant::now());
    let mut o = Observer::new(WatchConfig { unwatched_seconds: 5, ..cfg() }, t0);
    for _ in 0..2 {
        o.observe(&ev(&f, EventKind::ReaderStarted, "cam", json!({})), t0);
    }
    o.observe(&ev(&f, EventKind::ReaderStopped, "cam", json!({})), t0);
    assert!(o.tick(t0 + Duration::from_secs(60)).is_empty());
    o.observe(&ev(&f, EventKind::StreamRemoved, "cam", json!({})), t0);
    assert!(o.tick(t0 + Duration::from_secs(60)).is_empty());
    assert_eq!(o.next_tick(), None);
}

#[tokio::test(start_paused = true)]
async fn the_keepalive_ticks_on_its_period_without_a_burst_after_a_stall() {
    let t0 = Instant::now();
    let mut o = Observer::new(WatchConfig { keepalive_seconds: 10, ..cfg() }, t0);
    assert!(o.needs_ticks() && o.tick(t0 + Duration::from_secs(9)).is_empty());
    let first = o.tick(t0 + Duration::from_secs(10));
    assert_eq!((first.len(), first[0].kind), (1, EventKind::ServerKeepalive));
    assert_eq!(first[0].data["uptime_seconds"], 10);
    // The process was frozen for a minute: one event, not six.
    assert_eq!(o.tick(t0 + Duration::from_secs(75)).len(), 1);
    assert_eq!(o.next_tick(), Some(t0 + Duration::from_secs(80)));
}

#[tokio::test(start_paused = true)]
async fn the_maps_are_bounded() {
    let (f, now) = (EventFactory::new(), Instant::now());
    let mut o = Observer::new(WatchConfig { unwatched_seconds: 1, ..cfg() }, now);
    for n in 0..(MAX_TRACKED + 100) {
        o.observe(&ev(&f, EventKind::StreamCreated, &format!("s{n}"), json!({})), now);
    }
    assert_eq!(o.streams.len(), MAX_TRACKED);
}
