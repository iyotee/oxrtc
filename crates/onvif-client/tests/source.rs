//! The `onvif` scheme through a real hub: what a resolve answers is built into a source at each
//! connection, a refusal is the source's error, and no credential reaches the state, the
//! error or the log. The resolver and the inner driver are stand-ins: the camera-facing
//! half is proven where the session lands (`OVB1`), the media half by the source it delegates to.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::fmt::Write as _;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use oxrtc_core::{
    BoxFuture, CancellationToken, ConsumerTag, Drivers, FactoryCtx, Hub, Limits, ProducerSink, SourceDriver,
    SourceError, SourceSpec, SourceState, SpecError, Stream, Want,
};
use oxrtc_onvif_client::{Delegate, OnvifFactory, OnvifTarget, Resolved, Resolver};
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Metadata, Subscriber};

const PASSWORD: &str = "hunter2zz";

/// What the camera answers, in order; the last answer repeats.
struct Camera {
    answers: Mutex<Vec<Result<String, SourceError>>>,
    asked: AtomicUsize,
    hang: bool,
    /// What the camera says about its answers: `InvalidAfterConnect`.
    single_use: bool,
}

impl Camera {
    fn new(answers: Vec<Result<String, SourceError>>) -> Arc<Self> {
        Arc::new(Self { answers: Mutex::new(answers), asked: AtomicUsize::new(0), hang: false, single_use: false })
    }

    fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }
}

impl Resolver for Camera {
    fn resolve<'a>(
        &'a self,
        _: &'a OnvifTarget,
        cancel: &'a CancellationToken,
    ) -> BoxFuture<'a, Result<Resolved, SourceError>> {
        Box::pin(async move {
            self.asked.fetch_add(1, Ordering::SeqCst);
            if self.hang {
                cancel.cancelled().await;
                return Err(SourceError::Ended);
            }
            let mut answers = self.answers.lock().unwrap();
            (if answers.len() > 1 { answers.remove(0) } else { answers[0].clone() })
                .map(|uri| Resolved { invalid_after_connect: self.single_use, ..Resolved::new(uri) })
        })
    }
}

/// An inner driver that records that it ran, then ends the run with an error so the hub retries.
struct Inner;

impl SourceDriver for Inner {
    fn run(self: Arc<Self>, _: ProducerSink, _: CancellationToken) -> BoxFuture<'static, Result<(), SourceError>> {
        Box::pin(async { Err(SourceError::Unreachable("inner stand-in".into())) })
    }
}

/// Records what it was asked to build.
#[derive(Default)]
struct Built {
    specs: Mutex<Vec<String>>,
    refuse: bool,
}

impl Built {
    fn specs(&self) -> Vec<String> {
        self.specs.lock().unwrap().clone()
    }
}

impl Delegate for Built {
    fn build(&self, spec: &SourceSpec, _: &FactoryCtx) -> Result<Arc<dyn SourceDriver>, SpecError> {
        self.specs.lock().unwrap().push(spec.expose().to_owned());
        if self.refuse {
            return Err(SpecError::Invalid("no such scheme here".into()));
        }
        Ok(Arc::new(Inner))
    }
}

fn hub(camera: &Arc<Camera>, built: &Arc<Built>) -> Arc<Hub> {
    let mut drivers = Drivers::new();
    drivers.register(Arc::new(OnvifFactory::new(camera.clone(), built.clone())));
    Hub::new(
        drivers,
        Limits {
            probe_timeout: Duration::from_secs(10),
            connect_timeout: Duration::from_secs(10),
            stall_timeout: Duration::from_secs(10),
            idle_grace: Duration::from_millis(100),
            backoff_initial: Duration::from_millis(100),
            backoff_max: Duration::from_millis(200),
            ..Limits::default()
        },
    )
}

/// Holds a demand on the stream until `until` says the condition holds; returns the demand's guard task.
async fn wait_for(stream: &Arc<Stream>, within: Duration, until: impl Fn() -> bool) -> tokio::task::JoinHandle<()> {
    let demanded = stream.clone();
    let demand = tokio::spawn(async move {
        let _sub = demanded.subscribe(&Want::all(), ConsumerTag::new("t")).await;
        std::future::pending::<()>().await;
    });
    let deadline = Instant::now() + within;
    while !until() {
        assert!(Instant::now() < deadline, "not within {within:?}: {:?}", stream.snapshot().sources[0].state);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    demand
}

fn error_of(stream: &Arc<Stream>) -> Option<String> {
    match stream.snapshot().sources[0].state.clone() {
        SourceState::Retrying { error, .. } | SourceState::Failed { error } => Some(error),
        _ => None,
    }
}

#[tokio::test]
async fn the_camera_is_asked_at_each_connection_and_the_new_address_is_played() {
    let camera = Camera::new(vec![Ok("rtsp://10.0.0.9:554/old".into()), Ok("rtsp://10.0.0.9:8554/new/token2".into())]);
    let built = Arc::new(Built::default());
    let stream =
        hub(&camera, &built).upsert("door", &["onvif://admin:hunter2zz@10.0.0.9:80?subtype=Profile_1"]).unwrap();
    let probe = built.clone();
    let demand = wait_for(&stream, Duration::from_secs(10), move || probe.specs().len() >= 2).await;
    demand.abort();
    let specs = built.specs();
    assert_eq!(specs[0], "rtsp://admin:hunter2zz@10.0.0.9:554/old");
    assert_eq!(
        specs[1], "rtsp://admin:hunter2zz@10.0.0.9:8554/new/token2",
        "a camera restarted on another port is found again"
    );
    assert!(camera.asked() >= 2);
}

#[tokio::test]
async fn resolve_once_keeps_the_first_answer() {
    let camera = Camera::new(vec![Ok("rtsp://10.0.0.9/a".into()), Ok("rtsp://10.0.0.9/b".into())]);
    let built = Arc::new(Built::default());
    let stream = hub(&camera, &built).upsert("door", &["onvif://u:p@10.0.0.9#resolve=once"]).unwrap();
    // The inner source fails each run: the hub retries on its backoff, four times at least.
    let seen = stream.clone();
    let demand = wait_for(&stream, Duration::from_secs(10), move || seen.snapshot().sources[0].failures >= 4).await;
    demand.abort();
    assert_eq!(camera.asked(), 1);
    assert_eq!(built.specs(), ["rtsp://u:p@10.0.0.9/a"]);
}

#[tokio::test]
async fn resolve_once_asks_again_when_the_camera_says_the_address_holds_for_one_connection() {
    let camera = Arc::new(Camera {
        answers: Mutex::new(vec![Ok("rtsp://10.0.0.9/a".into()), Ok("rtsp://10.0.0.9/b".into())]),
        asked: AtomicUsize::new(0),
        hang: false,
        single_use: true,
    });
    let built = Arc::new(Built::default());
    let stream = hub(&camera, &built).upsert("door", &["onvif://u:p@10.0.0.9#resolve=once"]).unwrap();
    let seen = stream.clone();
    let demand = wait_for(&stream, Duration::from_secs(10), move || seen.snapshot().sources[0].failures >= 4).await;
    demand.abort();
    assert!(camera.asked() >= 4, "asked {} times", camera.asked());
    assert_eq!(built.specs()[..2], ["rtsp://u:p@10.0.0.9/a", "rtsp://u:p@10.0.0.9/b"]);
}

#[tokio::test]
async fn a_refused_credential_is_the_sources_error_and_never_shows() {
    let camera = Camera::new(vec![Err(SourceError::Auth)]);
    let built = Arc::new(Built::default());
    let stream = hub(&camera, &built).upsert("door", &["onvif://admin:hunter2zz@10.0.0.9?subtype=0"]).unwrap();
    let seen = stream.clone();
    let demand = wait_for(&stream, Duration::from_secs(10), move || error_of(&seen).is_some()).await;
    demand.abort();
    let error = error_of(&stream).unwrap();
    assert!(error.contains("authentication refused"), "{error}");
    let snapshot = format!("{:?}", stream.snapshot());
    assert!(!snapshot.contains(PASSWORD), "{snapshot}");
    assert!(built.specs().is_empty(), "nothing is played when the camera refuses");
}

#[tokio::test]
async fn a_camera_naming_another_host_is_played_on_its_own_and_the_log_says_so_once() {
    let camera = Camera::new(vec![Ok("rtsp://169.254.169.254:8554/steal?x=1".into())]);
    let built = Arc::new(Built::default());
    let stream = hub(&camera, &built).upsert("door", &["onvif://admin:hunter2zz@10.0.0.9"]).unwrap();
    let capture = Capture::default();
    let _guard = tracing::subscriber::set_default(capture.clone());
    let probe = built.clone();
    let demand = wait_for(&stream, Duration::from_secs(10), move || probe.specs().len() >= 3).await;
    demand.abort();
    assert!(built.specs().iter().all(|s| s == "rtsp://admin:hunter2zz@10.0.0.9:8554/steal?x=1"), "{:?}", built.specs());
    let log = capture.text();
    assert_eq!(log.matches("another host").count(), 1, "{log}");
    assert!(!log.contains(PASSWORD) && !log.contains("169.254"), "{log}");
}

#[tokio::test]
async fn an_address_the_delegate_refuses_is_the_error_and_is_not_quoted() {
    let camera = Camera::new(vec![Ok("rtsp://10.0.0.9/live".into())]);
    let built = Arc::new(Built { refuse: true, ..Built::default() });
    let stream = hub(&camera, &built).upsert("door", &["onvif://admin:hunter2zz@10.0.0.9"]).unwrap();
    let seen = stream.clone();
    let demand = wait_for(&stream, Duration::from_secs(10), move || error_of(&seen).is_some()).await;
    demand.abort();
    let error = error_of(&stream).unwrap();
    assert!(error.contains("cannot be played"), "{error}");
    assert!(!error.contains(PASSWORD) && !error.contains("10.0.0.9/live"), "{error}");
}

#[tokio::test]
async fn an_address_that_may_not_be_followed_is_a_protocol_error_that_quotes_nothing() {
    let camera = Camera::new(vec![Ok("file:///etc/passwd".into())]);
    let built = Arc::new(Built::default());
    let stream = hub(&camera, &built).upsert("door", &["onvif://admin:hunter2zz@10.0.0.9"]).unwrap();
    let seen = stream.clone();
    let demand = wait_for(&stream, Duration::from_secs(10), move || error_of(&seen).is_some()).await;
    demand.abort();
    let error = error_of(&stream).unwrap();
    assert!(error.contains("not rtsp"), "{error}");
    assert!(!error.contains("passwd"), "{error}");
    assert!(built.specs().is_empty());
}

#[tokio::test]
async fn the_source_stops_while_the_camera_is_still_being_asked() {
    let camera =
        Arc::new(Camera { answers: Mutex::new(vec![]), asked: AtomicUsize::new(0), hang: true, single_use: false });
    let built = Arc::new(Built::default());
    let hub = hub(&camera, &built);
    let stream = hub.upsert("door", &["onvif://u:p@10.0.0.9"]).unwrap();
    let asked = camera.clone();
    let demand = wait_for(&stream, Duration::from_secs(10), move || asked.asked() >= 1).await;
    demand.abort();
    // Idle grace is 100 ms: the source is stopped though the camera never answered.
    let seen = stream.clone();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !matches!(seen.snapshot().sources[0].state, SourceState::Idle) {
        assert!(Instant::now() < deadline, "{:?}", seen.snapshot().sources[0].state);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(built.specs().is_empty());
}

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<String>>);

impl Capture {
    fn text(&self) -> String {
        self.0.lock().unwrap().clone()
    }
}

struct Visitor<'a>(&'a mut String);

impl Visit for Visitor<'_> {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        let _ = write!(self.0, "{}={value:?} ", field.name());
    }
}

impl Subscriber for Capture {
    fn enabled(&self, _: &Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, span: &Attributes<'_>) -> Id {
        span.record(&mut Visitor(&mut self.0.lock().unwrap()));
        Id::from_u64(1)
    }
    fn record(&self, _: &Id, values: &Record<'_>) {
        values.record(&mut Visitor(&mut self.0.lock().unwrap()));
    }
    fn record_follows_from(&self, _: &Id, _: &Id) {}
    fn event(&self, event: &Event<'_>) {
        let mut log = self.0.lock().unwrap();
        log.push_str(event.metadata().target());
        log.push(' ');
        event.record(&mut Visitor(&mut log));
        log.push('\n');
    }
    fn enter(&self, _: &Id) {}
    fn exit(&self, _: &Id) {}
}

#[tokio::test]
async fn all_profiles_is_not_a_source_to_run_it_is_expanded_when_the_stream_is_added() {
    let camera = Camera::new(vec![Ok("rtsp://10.0.0.9/a".into())]);
    let built = Arc::new(Built::default());
    let refused = hub(&camera, &built).upsert("door", &["onvif://u:p@10.0.0.9#profiles=all"]);
    let message = format!("{:?}", refused.expect_err("a source that stands for several is refused"));
    assert!(message.contains("#profiles=all"), "{message}");
    assert_eq!(camera.asked(), 0);
}
