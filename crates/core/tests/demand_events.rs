//! A stream's demand told to the application (HKC2): `demand` when it goes
//! from 0 to 1, `undemand` once it stayed at 0 for the close-after time, at
//! once when a reader of a gated stream gives up, and on the paused clock of
//! MediaMTX's measured timeline.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{FakeFactory, Script, hub_with, limits};
use oxrtc_core::{
    BoxFuture, Codec, ConsumerTag, DemandObserver, Event, GateCtx, GatePolicy, GateVerdict, Hub, SourceGate,
    SubscribeError, UndemandReason, Want,
};
use tokio::time::Instant;

/// What an observer and a gate saw, in the order they saw it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Seen {
    Demand(String),
    Undemand(String, UndemandReason),
    Wake(String),
    Sleep(String),
}

#[derive(Default)]
struct Log {
    seen: Mutex<Vec<(Instant, Seen)>>,
}

impl Log {
    fn push(&self, seen: Seen) {
        self.seen.lock().unwrap().push((Instant::now(), seen));
    }

    fn all(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().iter().map(|(_, seen)| seen.clone()).collect()
    }

    fn at(&self, wanted: &Seen) -> Vec<Instant> {
        self.seen.lock().unwrap().iter().filter(|(_, seen)| seen == wanted).map(|(at, _)| *at).collect()
    }

    fn count(&self, wanted: &Seen) -> usize {
        self.at(wanted).len()
    }
}

struct Observer(Arc<Log>);

impl DemandObserver for Observer {
    fn demand(&self, stream: &str) {
        self.0.push(Seen::Demand(stream.to_owned()));
    }

    fn undemand(&self, stream: &str, reason: UndemandReason) {
        self.0.push(Seen::Undemand(stream.to_owned(), reason));
    }
}

/// A gate for the stream `battery`: the wake takes `delay` (or never answers).
struct Gate {
    log: Arc<Log>,
    delay: Option<Duration>,
    policy: GatePolicy,
}

impl SourceGate for Gate {
    fn before_start(&self, ctx: GateCtx) -> BoxFuture<'_, GateVerdict> {
        Box::pin(async move {
            self.log.push(Seen::Wake(ctx.stream));
            match self.delay {
                Some(delay) => tokio::time::sleep(delay).await,
                None => std::future::pending::<()>().await,
            }
            GateVerdict::Go
        })
    }

    fn after_stop(&self, ctx: GateCtx) {
        self.log.push(Seen::Sleep(ctx.stream));
    }

    fn policy(&self, stream: &str) -> GatePolicy {
        if stream == "battery" { self.policy } else { GatePolicy::default() }
    }
}

fn policy(start_timeout: u64, close_after: u64) -> GatePolicy {
    GatePolicy {
        gated: true,
        start_timeout: Some(Duration::from_secs(start_timeout)),
        close_after: Some(Duration::from_secs(close_after)),
    }
}

fn hub(log: &Arc<Log>, gate: Option<Gate>) -> (Arc<Hub>, Arc<common::Fake>) {
    let factory = Arc::new(FakeFactory::default());
    let fake = factory.add("cam", Script::video(Codec::H264, Script::gop(5000)));
    let hub = hub_with(factory, limits());
    assert!(hub.set_demand_observer(Arc::new(Observer(log.clone()))));
    if let Some(gate) = gate {
        assert!(hub.set_gate(Arc::new(gate)));
    }
    (hub, fake)
}

async fn first_event(sub: &mut oxrtc_core::Subscription) {
    let event = tokio::time::timeout(Duration::from_secs(120), sub.recv()).await.unwrap().unwrap();
    assert!(matches!(event, Event::Tracks(_)), "{event:?}");
}

fn demand(name: &str) -> Seen {
    Seen::Demand(name.to_owned())
}

fn undemand(name: &str, reason: UndemandReason) -> Seen {
    Seen::Undemand(name.to_owned(), reason)
}

#[tokio::test(start_paused = true)]
async fn the_first_reader_tells_demand_and_the_undemand_follows_close_after_its_last_one_left() {
    let log = Arc::new(Log::default());
    let gate = Gate { log: log.clone(), delay: Some(Duration::from_millis(1500)), policy: policy(20, 10) };
    let (hub, _fake) = hub(&log, Some(gate));
    let stream = hub.upsert("battery", &["fake:cam"]).unwrap();
    assert!(log.all().is_empty(), "a stream nobody reads has no demand");
    let mut sub = stream.subscribe(&Want::all(), ConsumerTag::new("test")).await.unwrap();
    first_event(&mut sub).await;
    // The event, then the wake: MediaMTX's order.
    assert_eq!(log.all(), [demand("battery"), Seen::Wake("battery".into())]);
    let left = Instant::now();
    drop(sub);
    tokio::time::sleep(Duration::from_secs(9)).await;
    assert_eq!(log.count(&undemand("battery", UndemandReason::Idle)), 0);
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let told = log.at(&undemand("battery", UndemandReason::Idle));
    let slept = log.at(&Seen::Sleep("battery".into()));
    assert_eq!((told.len(), slept.len()), (1, 1));
    let after = told[0] - left;
    assert!(after >= Duration::from_secs(10) && after < Duration::from_millis(10100), "{after:?}");
    // The undemand, then the sources' stop.
    assert!(told[0] <= slept[0]);
    let order: Vec<Seen> = log.all().into_iter().filter(|seen| !matches!(seen, Seen::Wake(_))).collect();
    assert_eq!(order, [demand("battery"), undemand("battery", UndemandReason::Idle), Seen::Sleep("battery".into())]);
}

#[tokio::test(start_paused = true)]
async fn an_ungated_stream_is_followed_too_on_the_limits_idle_grace() {
    let log = Arc::new(Log::default());
    let (hub, _fake) = hub(&log, None);
    let stream = hub.upsert("plain", &["fake:cam"]).unwrap();
    let mut sub = stream.subscribe(&Want::all(), ConsumerTag::new("test")).await.unwrap();
    first_event(&mut sub).await;
    let left = Instant::now();
    drop(sub);
    tokio::time::sleep(Duration::from_secs(5)).await;
    let told = log.at(&undemand("plain", UndemandReason::Idle));
    assert_eq!(told.len(), 1, "{:?}", log.all());
    // The limits of the test hub say one second.
    let after = told[0] - left;
    assert!(after >= Duration::from_secs(1) && after < Duration::from_millis(1100), "{after:?}");
}

#[tokio::test(start_paused = true)]
async fn a_reader_back_inside_close_after_cancels_the_undemand_and_tells_no_second_demand() {
    let log = Arc::new(Log::default());
    let gate = Gate { log: log.clone(), delay: Some(Duration::from_millis(100)), policy: policy(20, 10) };
    let (hub, _fake) = hub(&log, Some(gate));
    let stream = hub.upsert("battery", &["fake:cam"]).unwrap();
    let mut first = stream.subscribe(&Want::all(), ConsumerTag::new("test")).await.unwrap();
    first_event(&mut first).await;
    drop(first);
    tokio::time::sleep(Duration::from_secs(6)).await;
    let mut second = stream.subscribe(&Want::all(), ConsumerTag::new("test")).await.unwrap();
    first_event(&mut second).await;
    // The first reader's close-after time ran out while the second one read.
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert_eq!(log.count(&demand("battery")), 1);
    assert_eq!(log.count(&undemand("battery", UndemandReason::Idle)), 0);
    let left = Instant::now();
    drop(second);
    tokio::time::sleep(Duration::from_secs(11)).await;
    let told = log.at(&undemand("battery", UndemandReason::Idle));
    assert_eq!(told.len(), 1);
    assert!(told[0] - left >= Duration::from_secs(10));
}

#[tokio::test(start_paused = true)]
async fn overlapping_readers_are_one_demand_and_one_undemand_after_the_last() {
    let log = Arc::new(Log::default());
    let gate = Gate { log: log.clone(), delay: Some(Duration::from_millis(100)), policy: policy(20, 3) };
    let (hub, _fake) = hub(&log, Some(gate));
    let stream = hub.upsert("battery", &["fake:cam"]).unwrap();
    let mut a = stream.subscribe(&Want::all(), ConsumerTag::new("a")).await.unwrap();
    let mut b = stream.subscribe(&Want::all(), ConsumerTag::new("b")).await.unwrap();
    first_event(&mut a).await;
    first_event(&mut b).await;
    drop(a);
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert_eq!(log.count(&undemand("battery", UndemandReason::Idle)), 0, "one reader is still there");
    drop(b);
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(log.count(&demand("battery")), 1);
    assert_eq!(log.count(&undemand("battery", UndemandReason::Idle)), 1);
}

#[tokio::test(start_paused = true)]
async fn a_preload_is_a_demand() {
    let log = Arc::new(Log::default());
    let (hub, _fake) = hub(&log, None);
    let stream = hub.upsert("plain", &["fake:cam"]).unwrap();
    let held = stream.preload(&Want::all()).await.unwrap();
    assert_eq!(log.all(), [demand("plain")]);
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert_eq!(log.count(&undemand("plain", UndemandReason::Idle)), 0, "held, so no undemand");
    drop(held);
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(log.count(&undemand("plain", UndemandReason::Idle)), 1);
}

#[tokio::test(start_paused = true)]
async fn a_reader_that_times_out_ends_the_demand_at_once_and_the_sleep_waits_for_close_after() {
    let log = Arc::new(Log::default());
    let gate = Gate { log: log.clone(), delay: None, policy: policy(6, 3) };
    let (hub, fake) = hub(&log, Some(gate));
    let stream = hub.upsert("battery", &["fake:cam"]).unwrap();
    let started = Instant::now();
    let end = stream.subscribe(&Want::all(), ConsumerTag::new("test")).await.err().unwrap();
    assert!(matches!(end, SubscribeError::NoMatchingSource), "{end:?}");
    let told = log.at(&undemand("battery", UndemandReason::TimedOut));
    assert_eq!(told.len(), 1, "{:?}", log.all());
    let after = told[0] - started;
    assert!(after >= Duration::from_secs(6) && after < Duration::from_millis(6100), "{after:?}");
    tokio::time::sleep(Duration::from_secs(5)).await;
    // The close-after time passes with nothing more told for this demand.
    assert_eq!(log.count(&undemand("battery", UndemandReason::Idle)), 0);
    assert_eq!(log.count(&Seen::Sleep("battery".into())), 1, "the camera is put to sleep at close_after");
    assert_eq!(fake.runs(), 0);
    // The next reader announces a demand of its own.
    let _ = stream.subscribe(&Want::all(), ConsumerTag::new("again")).await;
    assert_eq!(log.count(&demand("battery")), 2);
}

#[tokio::test(start_paused = true)]
async fn the_tracks_that_come_after_the_timeout_are_kept_for_the_next_reader() {
    let log = Arc::new(Log::default());
    let gate = Gate { log: log.clone(), delay: Some(Duration::from_secs(5)), policy: policy(3, 20) };
    let (hub, fake) = hub(&log, Some(gate));
    let stream = hub.upsert("battery", &["fake:cam"]).unwrap();
    let end = stream.subscribe(&Want::all(), ConsumerTag::new("late")).await.err().unwrap();
    assert!(matches!(end, SubscribeError::NoMatchingSource), "{end:?}");
    assert_eq!(log.count(&undemand("battery", UndemandReason::TimedOut)), 1);
    // The camera wakes at 5 s, two seconds after the reader gave up.
    tokio::time::sleep(Duration::from_secs(4)).await;
    let mut next = stream.subscribe(&Want::all(), ConsumerTag::new("next")).await.unwrap();
    first_event(&mut next).await;
    assert_eq!(log.count(&Seen::Wake("battery".into())), 1, "the camera is awake: no second wake");
    assert_eq!(fake.runs(), 1);
    assert_eq!(log.count(&demand("battery")), 2);
}

#[tokio::test(start_paused = true)]
async fn the_stream_removed_during_its_demand_tells_closed_once_and_then_nothing() {
    let log = Arc::new(Log::default());
    let (hub, _fake) = hub(&log, None);
    let stream = hub.upsert("plain", &["fake:cam"]).unwrap();
    let mut sub = stream.subscribe(&Want::all(), ConsumerTag::new("test")).await.unwrap();
    first_event(&mut sub).await;
    assert!(hub.remove("plain"));
    assert_eq!(log.all(), [demand("plain"), undemand("plain", UndemandReason::Closed)]);
    drop(sub);
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert_eq!(log.all().len(), 2, "{:?}", log.all());
}

#[tokio::test(start_paused = true)]
async fn the_observer_is_set_once_and_a_hub_without_one_tells_nobody() {
    let log = Arc::new(Log::default());
    let (hub, _fake) = hub(&log, None);
    assert!(!hub.set_demand_observer(Arc::new(Observer(log.clone()))));
    let factory = Arc::new(FakeFactory::default());
    factory.add("cam", Script::video(Codec::H264, Script::gop(5000)));
    let bare = hub_with(factory, limits());
    let stream = bare.upsert("plain", &["fake:cam"]).unwrap();
    let mut sub = stream.subscribe(&Want::all(), ConsumerTag::new("test")).await.unwrap();
    first_event(&mut sub).await;
    drop(sub);
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(log.all().is_empty());
}
