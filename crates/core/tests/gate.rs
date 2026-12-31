//! The gate of a source (HKC1): what is asked before a source starts and said
//! after it stopped, on a paused clock. A battery camera is woken by a gate
//! that takes a while to answer; the reader waits for it, is not told of a
//! failure, and the camera is put to sleep `close_after` after the last
//! reader left.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{FakeFactory, Script, hub_with, limits};
use oxrtc_core::{
    BoxFuture, Codec, ConsumerTag, Event, GateCtx, GatePolicy, GateVerdict, Hub, SourceGate, SourceState,
    SubscribeError, Want,
};
use tokio::time::Instant;

#[derive(Default)]
struct Calls {
    starts: Vec<(Instant, GateCtx)>,
    stops: Vec<(Instant, GateCtx)>,
    dropped: usize,
}

struct FakeGate {
    delay: Duration,
    never: bool,
    verdicts: Mutex<VecDeque<GateVerdict>>,
    policy: GatePolicy,
    calls: Mutex<Calls>,
}

impl FakeGate {
    fn new(delay: Duration, policy: GatePolicy) -> Arc<Self> {
        Arc::new(Self { delay, never: false, verdicts: Mutex::default(), policy, calls: Mutex::default() })
    }

    fn gated(close_after: Option<Duration>, start_timeout: Option<Duration>) -> GatePolicy {
        GatePolicy { gated: true, start_timeout, close_after }
    }

    fn starts(&self) -> usize {
        self.calls.lock().unwrap().starts.len()
    }

    fn stops(&self) -> usize {
        self.calls.lock().unwrap().stops.len()
    }
}

/// Counts a `before_start` future that was dropped before it answered.
struct Watch<'a> {
    gate: &'a FakeGate,
    answered: bool,
}

impl Drop for Watch<'_> {
    fn drop(&mut self) {
        if !self.answered {
            self.gate.calls.lock().unwrap().dropped += 1;
        }
    }
}

impl SourceGate for FakeGate {
    fn before_start(&self, ctx: GateCtx) -> BoxFuture<'_, GateVerdict> {
        Box::pin(async move {
            self.calls.lock().unwrap().starts.push((Instant::now(), ctx));
            let mut watch = Watch { gate: self, answered: false };
            if self.never {
                std::future::pending::<()>().await;
            }
            tokio::time::sleep(self.delay).await;
            watch.answered = true;
            self.verdicts.lock().unwrap().pop_front().unwrap_or(GateVerdict::Go)
        })
    }

    fn after_stop(&self, ctx: GateCtx) {
        self.calls.lock().unwrap().stops.push((Instant::now(), ctx));
    }

    fn policy(&self, stream: &str) -> GatePolicy {
        if stream == "battery" { self.policy } else { GatePolicy::default() }
    }
}

fn setup(script: Script, gate: &Arc<FakeGate>) -> (Arc<Hub>, Arc<common::Fake>) {
    let factory = Arc::new(FakeFactory::default());
    let fake = factory.add("cam", script);
    let hub = hub_with(factory, limits());
    assert!(hub.set_gate(gate.clone()));
    (hub, fake)
}

fn state(hub: &Hub, name: &str) -> SourceState {
    hub.get(name).unwrap().snapshot().sources[0].state.clone()
}

async fn first_event(sub: &mut oxrtc_core::Subscription) -> Event {
    tokio::time::timeout(Duration::from_secs(120), sub.recv()).await.unwrap().unwrap()
}

#[tokio::test(start_paused = true)]
async fn the_reader_waits_for_the_wake_and_is_told_of_no_failure() {
    let gate = FakeGate::new(Duration::from_millis(1500), FakeGate::gated(None, None));
    let (hub, fake) = setup(Script::video(Codec::H264, Script::gop(5000)), &gate);
    let stream = hub.upsert("battery", &["fake:cam"]).unwrap();
    let started = Instant::now();
    let mut sub = stream.subscribe(&Want::all(), ConsumerTag::new("test")).await.unwrap();
    assert!(matches!(first_event(&mut sub).await, Event::Tracks(_)));
    let waited = started.elapsed();
    assert!(waited >= Duration::from_millis(1500) && waited < Duration::from_millis(1700), "{waited:?}");
    assert_eq!(gate.starts(), 1);
    assert_eq!(fake.runs(), 1);
    let snapshot = stream.snapshot();
    assert_eq!(snapshot.sources[0].failures, 0);
    assert_eq!(snapshot.sources[0].last_error, None);
}

#[tokio::test(start_paused = true)]
async fn the_source_shows_waking_while_the_gate_answers() {
    let gate = FakeGate::new(Duration::from_secs(5), FakeGate::gated(None, Some(Duration::from_secs(20))));
    let (hub, fake) = setup(Script::video(Codec::H264, Script::gop(5000)), &gate);
    let stream = hub.upsert("battery", &["fake:cam"]).unwrap();
    let reader = tokio::spawn({
        let stream = stream.clone();
        async move { stream.subscribe(&Want::all(), ConsumerTag::new("test")).await.map(|_| ()) }
    });
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(state(&hub, "battery"), SourceState::Waking { attempt: 0 });
    assert_eq!(fake.runs(), 0, "the driver does not start before the gate answers");
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert!(matches!(state(&hub, "battery"), SourceState::Connecting { .. } | SourceState::Running));
    reader.await.unwrap().unwrap();
    assert_eq!(fake.runs(), 1);
}

#[tokio::test(start_paused = true)]
async fn the_sleep_comes_close_after_the_last_reader_left_not_before() {
    let gate = FakeGate::new(Duration::from_millis(100), FakeGate::gated(Some(Duration::from_secs(10)), None));
    let (hub, _fake) = setup(Script::video(Codec::H264, Script::gop(5000)), &gate);
    let stream = hub.upsert("battery", &["fake:cam"]).unwrap();
    let mut sub = stream.subscribe(&Want::all(), ConsumerTag::new("test")).await.unwrap();
    first_event(&mut sub).await;
    let left = Instant::now();
    drop(sub);
    // The limits' own idle grace is 1 s: the gate's close_after replaces it.
    tokio::time::sleep(Duration::from_secs(9)).await;
    assert_eq!(gate.stops(), 0, "{:?}", left.elapsed());
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(gate.stops(), 1);
    let (at, ctx) = gate.calls.lock().unwrap().stops[0].clone();
    let after = at - left;
    assert!(after >= Duration::from_secs(10) && after < Duration::from_millis(10500), "{after:?}");
    assert_eq!((ctx.stream.as_str(), ctx.source_index), ("battery", 0));
}

#[tokio::test(start_paused = true)]
async fn a_reader_back_inside_close_after_cancels_the_sleep() {
    let gate = FakeGate::new(Duration::from_millis(100), FakeGate::gated(Some(Duration::from_secs(10)), None));
    let (hub, fake) = setup(Script::video(Codec::H264, Script::gop(5000)), &gate);
    let stream = hub.upsert("battery", &["fake:cam"]).unwrap();
    let mut first = stream.subscribe(&Want::all(), ConsumerTag::new("test")).await.unwrap();
    first_event(&mut first).await;
    drop(first);
    tokio::time::sleep(Duration::from_secs(6)).await;
    let mut second = stream.subscribe(&Want::all(), ConsumerTag::new("test")).await.unwrap();
    first_event(&mut second).await;
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert_eq!((gate.starts(), gate.stops(), fake.runs()), (1, 0, 1), "one wake, no sleep, one run");
}

#[tokio::test(start_paused = true)]
async fn readers_at_once_make_one_wake() {
    let gate = FakeGate::new(Duration::from_secs(2), FakeGate::gated(None, Some(Duration::from_secs(20))));
    let (hub, _fake) = setup(Script::video(Codec::H264, Script::gop(5000)), &gate);
    let stream = hub.upsert("battery", &["fake:cam"]).unwrap();
    let readers: Vec<_> = (0..4)
        .map(|_| {
            let stream = stream.clone();
            tokio::spawn(async move { stream.subscribe(&Want::all(), ConsumerTag::new("test")).await.map(|_| ()) })
        })
        .collect();
    for reader in readers {
        reader.await.unwrap().unwrap();
    }
    assert_eq!(gate.starts(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_refused_wake_fails_the_attempt_and_the_backoff_applies() {
    let gate = FakeGate::new(Duration::from_millis(50), FakeGate::gated(None, Some(Duration::from_secs(30))));
    gate.verdicts.lock().unwrap().extend([
        GateVerdict::Fail("the wake answered 503".to_owned()),
        GateVerdict::Fail("the wake answered 503".to_owned()),
    ]);
    let (hub, fake) = setup(Script::video(Codec::H264, Script::gop(5000)), &gate);
    let stream = hub.upsert("battery", &["fake:cam"]).unwrap();
    let started = Instant::now();
    let mut sub = stream.subscribe(&Want::all(), ConsumerTag::new("test")).await.unwrap();
    assert!(matches!(first_event(&mut sub).await, Event::Tracks(_)));
    // Two refusals, the backoff (100 ms, then about twice) between them.
    let waited = started.elapsed();
    assert!(waited >= Duration::from_millis(300), "{waited:?}");
    let attempts: Vec<u32> = gate.calls.lock().unwrap().starts.iter().map(|(_, ctx)| ctx.attempt).collect();
    assert_eq!(attempts, [0, 1, 2], "each attempt wakes again, counting the failures");
    assert_eq!(fake.runs(), 1, "the driver ran only once the gate said go");
    assert_eq!(stream.snapshot().sources[0].failures, 2);
}

#[tokio::test(start_paused = true)]
async fn a_wake_that_never_answers_gives_the_reader_the_no_track_end_at_start_timeout() {
    let mut gate = FakeGate::new(Duration::ZERO, FakeGate::gated(None, Some(Duration::from_secs(7))));
    Arc::get_mut(&mut gate).unwrap().never = true;
    let (hub, fake) = setup(Script::video(Codec::H264, Script::gop(5000)), &gate);
    let stream = hub.upsert("battery", &["fake:cam"]).unwrap();
    let started = Instant::now();
    let end = stream.subscribe(&Want::all(), ConsumerTag::new("test")).await.err().unwrap();
    assert!(matches!(end, SubscribeError::NoMatchingSource), "{end:?}");
    let waited = started.elapsed();
    // The limits say 2 s and 28 s: the gate's 7 s replaces both.
    assert!(waited >= Duration::from_secs(7) && waited < Duration::from_millis(7200), "{waited:?}");
    assert_eq!(fake.runs(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_gate_that_never_answers_holds_the_attempt_for_sixty_seconds_at_most() {
    let mut gate = FakeGate::new(Duration::ZERO, FakeGate::gated(None, Some(Duration::from_secs(200))));
    Arc::get_mut(&mut gate).unwrap().never = true;
    let (hub, _fake) = setup(Script::video(Codec::H264, Script::gop(5000)), &gate);
    let stream = hub.upsert("battery", &["fake:cam"]).unwrap();
    let held = tokio::spawn({
        let stream = stream.clone();
        async move { stream.preload(&Want::all()).await.map(|_| ()) }
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    tokio::time::sleep(Duration::from_secs(59)).await;
    assert!(matches!(state(&hub, "battery"), SourceState::Waking { .. }));
    tokio::time::sleep(Duration::from_secs(2)).await;
    // The attempt failed (the backoff is under a second) and the next one is
    // already asking the gate again.
    let snapshot = stream.snapshot();
    let error = snapshot.sources[0].last_error.clone().unwrap_or_default();
    assert!(error.contains("did not answer in time"), "{error}");
    assert_eq!(snapshot.sources[0].failures, 1);
    held.abort();
}

#[tokio::test(start_paused = true)]
async fn the_demand_going_cancels_the_wake_and_the_gate_is_told_the_source_stopped() {
    let gate = FakeGate::new(
        Duration::from_secs(30),
        FakeGate::gated(Some(Duration::from_secs(2)), Some(Duration::from_secs(1))),
    );
    let (hub, fake) = setup(Script::video(Codec::H264, Script::gop(5000)), &gate);
    let stream = hub.upsert("battery", &["fake:cam"]).unwrap();
    // The reader gives up at the start timeout (1 s), leaving no demand.
    let end = stream.subscribe(&Want::all(), ConsumerTag::new("test")).await.err().unwrap();
    assert!(matches!(end, SubscribeError::NoMatchingSource), "{end:?}");
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(gate.calls.lock().unwrap().dropped, 1, "the request was dropped, not left running");
    assert_eq!(gate.stops(), 1, "the wake may have reached the camera: it is told it can sleep");
    assert_eq!(fake.runs(), 0);
    assert_eq!(state(&hub, "battery"), SourceState::Idle);
}

#[tokio::test(start_paused = true)]
async fn a_source_that_dropped_is_woken_again_before_its_next_attempt() {
    let gate = FakeGate::new(Duration::from_millis(200), FakeGate::gated(None, Some(Duration::from_secs(20))));
    let mut script = Script::video(Codec::H264, Script::gop(10));
    script.after = common::After::End;
    script.outage = 0..0;
    let (hub, fake) = setup(script, &gate);
    let stream = hub.upsert("battery", &["fake:cam"]).unwrap();
    let _sub = stream.subscribe(&Want::all(), ConsumerTag::new("test")).await.unwrap();
    tokio::time::sleep(Duration::from_secs(20)).await;
    assert!(fake.runs() >= 2, "{} runs", fake.runs());
    // The backoff's length is drawn at random, so the 20 s may end in the 200 ms
    // of a wake: that one's run is still to come.
    let waking = usize::from(matches!(state(&hub, "battery"), SourceState::Waking { .. }));
    assert_eq!(gate.starts(), fake.runs() + waking, "one wake before each run");
}

#[tokio::test(start_paused = true)]
async fn an_ungated_stream_is_started_at_once_and_never_asked() {
    let gate = FakeGate::new(Duration::from_secs(5), FakeGate::gated(None, None));
    let (hub, fake) = setup(Script::video(Codec::H264, Script::gop(5000)), &gate);
    let stream = hub.upsert("other", &["fake:cam"]).unwrap();
    let started = Instant::now();
    let mut sub = stream.subscribe(&Want::all(), ConsumerTag::new("test")).await.unwrap();
    first_event(&mut sub).await;
    assert!(started.elapsed() < Duration::from_secs(1));
    drop(sub);
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert_eq!((gate.starts(), gate.stops(), fake.runs()), (0, 0, 1));
}

#[tokio::test(start_paused = true)]
async fn the_gate_is_set_once() {
    let gate = FakeGate::new(Duration::ZERO, FakeGate::gated(None, None));
    let (hub, _) = setup(Script::video(Codec::H264, Script::gop(5000)), &gate);
    assert!(!hub.set_gate(gate));
}

#[tokio::test(start_paused = true)]
async fn a_restart_puts_the_old_run_to_sleep_and_wakes_the_new_one() {
    let gate = FakeGate::new(Duration::from_millis(100), FakeGate::gated(None, Some(Duration::from_secs(20))));
    let (hub, fake) = setup(Script::video(Codec::H264, Script::gop(5000)), &gate);
    let stream = hub.upsert("battery", &["fake:cam"]).unwrap();
    let mut sub = stream.subscribe(&Want::all(), ConsumerTag::new("test")).await.unwrap();
    first_event(&mut sub).await;
    let drain = tokio::spawn(async move { while sub.recv().await.is_ok() {} });
    assert_eq!(hub.restart("battery"), Some(1));
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(gate.stops(), 1, "the run that was replaced said it stopped");
    assert_eq!(gate.starts(), 2, "the slot that took its place wakes the camera again");
    assert!(fake.runs() >= 2);
    drain.abort();
}
