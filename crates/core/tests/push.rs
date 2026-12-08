//! Outbound pushes, end to end, on scripted sources, a scripted destination
//! and virtual time.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{FakeFactory, Script, limits};
use oxrtc_core::{
    BoxFuture, Codec, Drivers, Event, Hub, Limits, PushDriver, PushError, PushLimits, PushOrigin, PushRefusal,
    PushSession, PushSnapshot, PushState, SourceSpec, SpecError, Want,
};
use tokio::time::Instant;

/// What one run of the destination does.
#[derive(Clone)]
enum Act {
    /// Fails before it takes anything.
    Refuse(PushError),
    /// Takes the push and reads the stream until the push is stopped, then
    /// says goodbye.
    Take,
    /// Takes the push, reads for this long and closes.
    TakeFor(Duration),
    /// Takes the push and never returns, whatever it is told.
    Deaf,
}

/// A destination: `to://<host>/...`, scripted per host.
#[derive(Default)]
struct Destination {
    /// Per host, what each run does; the last one goes on.
    acts: Mutex<HashMap<String, Vec<Act>>>,
    /// When each run began.
    runs: Mutex<HashMap<String, Vec<Instant>>>,
    goodbyes: AtomicUsize,
    dropped: Arc<AtomicUsize>,
}

struct Dropped(Arc<AtomicUsize>);

impl Drop for Dropped {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

fn host(destination: &SourceSpec) -> String {
    let authority = destination.target().trim_start_matches('/').split('/').next().unwrap_or_default();
    authority.rsplit('@').next().unwrap_or_default().to_owned()
}

impl Destination {
    fn plan(&self, host: &str, acts: &[Act]) {
        self.acts.lock().unwrap().insert(host.to_owned(), acts.to_vec());
    }

    fn runs(&self, host: &str) -> Vec<Instant> {
        self.runs.lock().unwrap().get(host).cloned().unwrap_or_default()
    }

    fn next(&self, host: &str) -> Act {
        let mut runs = self.runs.lock().unwrap();
        let runs = runs.entry(host.to_owned()).or_default();
        runs.push(Instant::now());
        let acts = self.acts.lock().unwrap();
        match acts.get(host) {
            Some(acts) => acts.get(runs.len() - 1).or(acts.last()).cloned().unwrap_or(Act::Take),
            None => Act::Take,
        }
    }
}

struct Driver(Arc<Destination>);

async fn read(session: &PushSession) -> Result<(), PushError> {
    let mut subscription = session.subscribe(&Want::all()).await?;
    loop {
        if let Event::Frame { frame, .. } = subscription.recv().await? {
            session.sent(frame.data.len() as u64);
        }
    }
}

impl PushDriver for Driver {
    fn schemes(&self) -> &[&'static str] {
        &["to", "tos"]
    }

    fn check(&self, destination: &SourceSpec) -> Result<(), SpecError> {
        if destination.target().starts_with("//") { Ok(()) } else { Err(SpecError::Invalid("to: needs //host".into())) }
    }

    fn run(self: Arc<Self>, session: PushSession) -> BoxFuture<'static, Result<(), PushError>> {
        Box::pin(async move {
            let act = self.0.next(&host(session.destination()));
            let _dropped = Dropped(self.0.dropped.clone());
            let cancelled = session.cancelled();
            match act {
                Act::Refuse(error) => Err(error),
                Act::Take => {
                    session.connected(Some("192.0.2.7:1935"));
                    tokio::select! {
                        biased;
                        () = cancelled.cancelled() => {
                            self.0.goodbyes.fetch_add(1, Ordering::SeqCst);
                            Ok(())
                        }
                        ended = read(&session) => ended,
                    }
                }
                Act::TakeFor(time) => {
                    session.connected(None);
                    match tokio::time::timeout(time, read(&session)).await {
                        Ok(ended) => ended,
                        Err(_) => Ok(()),
                    }
                }
                Act::Deaf => {
                    session.connected(None);
                    std::future::pending().await
                }
            }
        })
    }
}

struct Rig {
    hub: Arc<Hub>,
    camera: Arc<common::Fake>,
    destination: Arc<Destination>,
}

/// A hub with an on-demand camera `fake:cam` that never stops sending.
fn rig(change: impl FnOnce(&mut Limits)) -> Rig {
    let factory = Arc::new(FakeFactory::default());
    let camera = factory.add("cam", Script::video(Codec::H264, (0..200_000).map(|i| (0, i % 25 == 0)).collect()));
    let destination = Arc::new(Destination::default());
    let mut drivers = Drivers::new();
    drivers.register(factory);
    drivers.register_push(Arc::new(Driver(destination.clone())));
    let mut limits = limits();
    change(&mut limits);
    Rig { hub: Hub::new(drivers, limits), camera, destination }
}

fn one(hub: &Hub) -> PushSnapshot {
    let all = hub.pushes();
    assert_eq!(all.len(), 1, "{all:?}");
    all[0].clone()
}

async fn settle(time: Duration) {
    tokio::time::sleep(time).await;
}

const SECOND: Duration = Duration::from_secs(1);

#[tokio::test(start_paused = true)]
async fn a_push_is_a_consumer_that_holds_the_camera_until_it_is_removed() {
    let r = rig(|_| {});
    let stream = r.hub.upsert("cam", &["fake:cam"]).unwrap();
    assert_eq!(r.camera.runs(), 0);
    let id = r.hub.add_push("cam", "to://a/live/streamkey99", PushOrigin::Api).unwrap();
    settle(60 * SECOND).await;
    assert_eq!((r.camera.runs(), r.camera.active()), (1, 1), "held past the idle grace");
    let push = one(&r.hub);
    assert_eq!((push.id, push.state, push.protocol, push.restarts), (id, PushState::Sending, "to", 0));
    assert!(push.bytes > 1_000, "{}", push.bytes);
    assert_eq!(push.remote.as_deref(), Some("192.0.2.7:1935"));
    assert!(push.uptime.unwrap() >= 59 * SECOND);
    let consumers = stream.snapshot().consumers;
    assert_eq!(consumers.len(), 1);
    assert_eq!(consumers[0].kind, "to");
    assert_eq!(consumers[0].protocol.as_deref(), Some("to"));
    assert_eq!(consumers[0].url.as_deref(), Some("to://a/live/streamkey99"));
    assert_eq!(consumers[0].remote.as_deref(), Some("192.0.2.7:1935"));

    assert!(r.hub.remove_push(id));
    assert!(!r.hub.remove_push(id));
    assert!(r.hub.pushes().is_empty());
    settle(10 * SECOND).await;
    assert_eq!(r.camera.active(), 0, "released");
    assert_eq!(r.destination.goodbyes.load(Ordering::SeqCst), 1);
    assert!(stream.snapshot().consumers.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_destination_that_is_down_is_retried_quickly_then_every_30_s_and_never_opens_the_camera() {
    let r = rig(|_| {});
    r.hub.upsert("cam", &["fake:cam"]).unwrap();
    r.destination.plan("a", &[Act::Refuse(PushError::Unreachable("connection refused".into()))]);
    r.hub.add_push("cam", "to://a/live/k", PushOrigin::Api).unwrap();
    settle(600 * SECOND).await;
    let runs = r.destination.runs("a");
    let gaps: Vec<Duration> = runs.windows(2).map(|w| w[1] - w[0]).collect();
    assert!(gaps[0] <= Duration::from_millis(625), "{gaps:?}");
    assert!(gaps.iter().all(|gap| *gap <= 30 * SECOND), "{gaps:?}");
    assert!(gaps.last().unwrap() >= &Duration::from_millis(22_500), "{gaps:?}");
    assert!(runs.len() < 35, "{}", runs.len());
    assert_eq!(r.camera.runs(), 0, "a dead destination does not hold the camera");
    let push = one(&r.hub);
    assert_eq!(push.state, PushState::Retrying);
    assert_eq!(push.error.as_deref(), Some("unreachable: connection refused"));
    assert_eq!(push.restarts as usize, runs.len() - 1);
}

#[tokio::test(start_paused = true)]
async fn a_camera_down_when_the_push_starts_is_pushed_once_it_is_back() {
    let r = rig(|_| {});
    r.camera.set_down(true);
    r.hub.upsert("cam", &["fake:cam"]).unwrap();
    r.hub.add_push("cam", "to://a/live/k", PushOrigin::Api).unwrap();
    settle(300 * SECOND).await;
    let runs = r.destination.runs("a").len();
    assert!(runs > 5, "tried again and again: {runs}");
    assert!(runs < 40, "a destination is not dialled in a loop for a camera that is down: {runs}");
    let push = one(&r.hub);
    assert_eq!(push.bytes, 0);
    let why = push.error.unwrap();
    assert!(why.starts_with("no media from the stream"), "kept while the next run waits for media: {why}");

    r.camera.set_down(false);
    settle(120 * SECOND).await;
    let push = one(&r.hub);
    assert_eq!((push.state, push.error), (PushState::Sending, None));
    assert!(push.bytes > 0);
}

#[tokio::test(start_paused = true)]
async fn a_refusal_and_bad_credentials_wait_on_the_slow_schedules_and_say_why_without_the_key() {
    let r = rig(|_| {});
    r.hub.upsert("cam", &["fake:cam"]).unwrap();
    r.destination.plan("a", &[Act::Refuse(PushError::Rejected("bad name topsecretkey".into()))]);
    r.destination.plan("b", &[Act::Refuse(PushError::Auth)]);
    r.hub.add_push("cam", "to://a/live#key=topsecretkey", PushOrigin::Api).unwrap();
    r.hub.add_push("cam", "to://u:p@b/live/k", PushOrigin::Api).unwrap();
    settle(120 * SECOND).await;
    let a = r.destination.runs("a");
    assert!(a[1] - a[0] >= Duration::from_millis(3_750), "{a:?}");
    let b = r.destination.runs("b");
    assert!(b[1] - b[0] >= Duration::from_millis(22_500), "{b:?}");
    let listed = format!("{:?}", r.hub.pushes());
    assert!(!listed.contains("topsecretkey"), "{listed}");
    assert_eq!(r.hub.pushes()[0].error.as_deref(), Some("refused by the destination: bad name ***"));
}

#[tokio::test(start_paused = true)]
async fn a_run_that_held_starts_the_waits_over() {
    let r = rig(|_| {});
    r.hub.upsert("cam", &["fake:cam"]).unwrap();
    let down = Act::Refuse(PushError::Unreachable("down".into()));
    let mut acts = vec![down.clone(); 8];
    acts.push(Act::TakeFor(30 * SECOND));
    acts.push(down);
    r.destination.plan("a", &acts);
    r.hub.add_push("cam", "to://a/live/k", PushOrigin::Api).unwrap();
    settle(200 * SECOND).await;
    let runs = r.destination.runs("a");
    assert!(runs[8] - runs[7] > 20 * SECOND, "the waits had grown: {runs:?}");
    // The ninth run held 30 s; the wait after it is the first again.
    assert!(runs[9] - runs[8] <= 30 * SECOND + Duration::from_millis(625), "{runs:?}");
}

#[tokio::test(start_paused = true)]
async fn a_push_added_by_the_api_ends_with_its_stream() {
    let r = rig(|_| {});
    r.hub.upsert("cam", &["fake:cam"]).unwrap();
    r.hub.add_push("cam", "to://a/live/k", PushOrigin::Api).unwrap();
    settle(SECOND).await;
    assert!(r.hub.remove("cam"));
    settle(SECOND).await;
    assert!(r.hub.pushes().is_empty());
    r.hub.upsert("cam", &["fake:cam"]).unwrap();
    settle(60 * SECOND).await;
    assert_eq!(r.destination.runs("a").len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_configured_push_waits_for_its_stream_and_follows_its_name() {
    let r = rig(|_| {});
    r.hub.add_push("cam", "to://a/live/k", PushOrigin::Configured).unwrap();
    settle(60 * SECOND).await;
    assert_eq!(one(&r.hub).state, PushState::Waiting);
    assert!(r.destination.runs("a").is_empty());
    r.hub.upsert("cam", &["fake:cam"]).unwrap();
    settle(SECOND).await;
    assert_eq!(one(&r.hub).state, PushState::Sending);

    // Its sources replaced: the same connection goes on.
    let factory_again = ["fake:cam", "fake:other"];
    let _ = r.hub.upsert("cam", &factory_again);
    settle(10 * SECOND).await;
    assert_eq!(r.destination.runs("a").len(), 1);
    assert_eq!(one(&r.hub).state, PushState::Sending);

    // Removed: it waits again, and starts again with the name.
    r.hub.remove("cam");
    settle(10 * SECOND).await;
    assert_eq!(one(&r.hub).state, PushState::Waiting);
    r.hub.upsert("cam", &["fake:cam"]).unwrap();
    settle(SECOND).await;
    assert_eq!(r.destination.runs("a").len(), 2);
    assert_eq!(one(&r.hub).state, PushState::Sending);
}

#[tokio::test(start_paused = true)]
async fn the_ninth_push_of_a_stream_and_the_65th_of_the_server_are_refused() {
    let r = rig(|_| {});
    assert_eq!((PushLimits::default().max_per_stream, PushLimits::default().max_total), (8, 64));
    for stream in 0..9 {
        r.hub.upsert(&format!("s{stream}"), &["fake:cam"]).unwrap();
    }
    let add = |stream: usize, n: usize| {
        r.hub.add_push(&format!("s{stream}"), &format!("to://h{stream}-{n}/live/k"), PushOrigin::Api)
    };
    for n in 0..8 {
        add(0, n).unwrap();
    }
    assert_eq!(add(0, 8), Err(PushRefusal::TooManyForStream(8)));
    // The same destination again is the same push, not one more.
    assert_eq!(add(0, 0), add(0, 0));
    for stream in 1..8 {
        for n in 0..8 {
            add(stream, n).unwrap();
        }
    }
    assert_eq!(r.hub.pushes().len(), 64);
    assert_eq!(add(8, 0), Err(PushRefusal::TooMany(64)));
}

#[tokio::test(start_paused = true)]
async fn what_cannot_be_pushed_is_said_when_it_is_asked() {
    let r = rig(|_| {});
    r.hub.upsert("cam", &["fake:cam"]).unwrap();
    let add = |stream: &str, dst: &str| r.hub.add_push(stream, dst, PushOrigin::Api);
    assert_eq!(add("cam", "rtmp://h/a/k"), Err(PushRefusal::NoDriver("rtmp".into())));
    assert!(matches!(add("cam", "to:nowhere"), Err(PushRefusal::Spec(SpecError::Invalid(_)))));
    assert!(matches!(add("cam", "nonsense"), Err(PushRefusal::Spec(_))));
    assert_eq!(add("gone", "to://h/a/k"), Err(PushRefusal::NoStream));
    assert_eq!(add("a b", "to://h/a/k"), Err(PushRefusal::BadName));
    assert!(r.hub.pushes().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_push_is_found_by_its_destination_as_written_or_as_listed() {
    let r = rig(|_| {});
    r.hub.upsert("cam", &["fake:cam"]).unwrap();
    let add = |dst: &str| r.hub.add_push("cam", dst, PushOrigin::Api).unwrap();
    let first = add("to://u:pass1@h/live");
    let second = add("to://u:pass2@h/live");
    assert_eq!(r.hub.find_pushes("cam", "to://u:pass2@h/live"), [second]);
    assert_eq!(r.hub.find_pushes("cam", "to://***@h/live"), [first, second]);
    assert!(r.hub.find_pushes("other", "to://u:pass2@h/live").is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_driver_that_does_not_hear_is_dropped_after_the_goodbye_time() {
    let r = rig(|_| {});
    r.hub.upsert("cam", &["fake:cam"]).unwrap();
    r.destination.plan("a", &[Act::Deaf]);
    let id = r.hub.add_push("cam", "to://a/live/k", PushOrigin::Api).unwrap();
    settle(SECOND).await;
    r.hub.remove_push(id);
    settle(Duration::from_millis(1_900)).await;
    assert_eq!(r.destination.dropped.load(Ordering::SeqCst), 0);
    settle(Duration::from_millis(200)).await;
    assert_eq!(r.destination.dropped.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn the_hubs_end_ends_every_push() {
    let r = rig(|_| {});
    r.hub.upsert("cam", &["fake:cam"]).unwrap();
    r.hub.add_push("cam", "to://a/live/k", PushOrigin::Api).unwrap();
    r.hub.add_push("later", "to://b/live/k", PushOrigin::Configured).unwrap();
    settle(SECOND).await;
    r.hub.shutdown();
    settle(5 * SECOND).await;
    assert!(r.hub.pushes().is_empty());
    assert_eq!(r.destination.goodbyes.load(Ordering::SeqCst), 1);
    assert_eq!(r.camera.active(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_stream_at_its_consumer_limit_says_so_in_the_listing() {
    let r = rig(|limits| limits.max_consumers_per_stream = 1);
    let stream = r.hub.upsert("cam", &["fake:cam"]).unwrap();
    let _viewer = stream.subscribe(&Want::all(), oxrtc_core::ConsumerTag::new("test")).await.unwrap();
    r.hub.add_push("cam", "to://a/live/k", PushOrigin::Api).unwrap();
    settle(100 * Duration::from_millis(1)).await;
    let error = one(&r.hub).error.unwrap();
    assert!(error.starts_with("no media from the stream:"), "{error}");
}
