//! Contract C-CHILD: a source that is another source. `FactoryCtx::child`
//! builds the driver of a resolved address with the same factories as any
//! source, bounded in depth, refusing a cycle, an alias and an unknown scheme,
//! and never putting a spec's text in a message.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use oxrtc_core::{
    BoxFuture, CancellationToken, Codec, ConsumerTag, Drivers, FactoryCtx, Frame, Hub, HubError, Limits,
    MAX_CHILD_DEPTH, ProducerSink, SourceDriver, SourceError, SourceFactory, SourceSpec, SpecError, TrackInfo, Want,
};

/// The address a relay resolves to: publishes frames until cancelled, or fails.
struct Leaf {
    fail: Option<SourceError>,
    cancelled: Arc<AtomicBool>,
}

impl SourceDriver for Leaf {
    fn run(
        self: Arc<Self>,
        sink: ProducerSink,
        cancel: CancellationToken,
    ) -> BoxFuture<'static, Result<(), SourceError>> {
        Box::pin(async move {
            if let Some(error) = &self.fail {
                return Err(error.clone());
            }
            // The hub stops a source by dropping its run, or by its token: either ends this.
            let _stopped = Stopped(self.cancelled.clone());
            sink.set_tracks(vec![TrackInfo::video(Codec::H264)]).unwrap();
            let key = bytes::Bytes::from_static(&[0, 0, 0, 2, 0x65, 0x88]);
            loop {
                tokio::select! {
                    () = cancel.cancelled() => return Ok(()),
                    () = tokio::time::sleep(Duration::from_millis(40)) => {
                        let _ = sink.publish(Frame::new(0, 0, true, key.clone()));
                    }
                }
            }
        })
    }
}

struct Stopped(Arc<AtomicBool>);

impl Drop for Stopped {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

struct LeafFactory {
    cancelled: Arc<AtomicBool>,
}

impl SourceFactory for LeafFactory {
    fn schemes(&self) -> &[&'static str] {
        &["leaf"]
    }

    fn build(&self, spec: &SourceSpec, _: &FactoryCtx) -> Result<Arc<dyn SourceDriver>, SpecError> {
        let fail = spec.target().strip_prefix("fail-").map(|why| SourceError::Declined(why.to_owned()));
        Ok(Arc::new(Leaf { fail, cancelled: self.cancelled.clone() }))
    }
}

/// `relay:<spec>`: runs the source `<spec>` as a child, at each run.
struct Relay {
    ctx: FactoryCtx,
    inner: SourceSpec,
    ended: Arc<Mutex<Vec<Result<(), SourceError>>>>,
}

impl SourceDriver for Relay {
    fn run(
        self: Arc<Self>,
        sink: ProducerSink,
        cancel: CancellationToken,
    ) -> BoxFuture<'static, Result<(), SourceError>> {
        Box::pin(async move {
            let child = self.ctx.child(&self.inner).map_err(|e| SourceError::Declined(e.to_string()))?;
            let result = child.run(sink, cancel).await;
            self.ended.lock().unwrap().push(result.clone());
            result
        })
    }
}

struct RelayFactory {
    ended: Arc<Mutex<Vec<Result<(), SourceError>>>>,
}

impl SourceFactory for RelayFactory {
    fn schemes(&self) -> &[&'static str] {
        &["relay"]
    }

    fn build(&self, spec: &SourceSpec, ctx: &FactoryCtx) -> Result<Arc<dyn SourceDriver>, SpecError> {
        let inner = SourceSpec::parse(spec.target())?;
        // Built once here too, so that a refusal is the upsert's.
        ctx.child(&inner)?;
        Ok(Arc::new(Relay { ctx: ctx.clone(), inner, ended: self.ended.clone() }))
    }
}

/// `again:x`: its own address is `again:x`.
struct Again;

impl SourceFactory for Again {
    fn schemes(&self) -> &[&'static str] {
        &["again"]
    }

    fn build(&self, spec: &SourceSpec, ctx: &FactoryCtx) -> Result<Arc<dyn SourceDriver>, SpecError> {
        ctx.child(spec)
    }
}

struct Rig {
    hub: Arc<Hub>,
    cancelled: Arc<AtomicBool>,
    ended: Arc<Mutex<Vec<Result<(), SourceError>>>>,
}

fn rig() -> Rig {
    let cancelled = Arc::new(AtomicBool::new(false));
    let ended = Arc::new(Mutex::new(Vec::new()));
    let mut drivers = Drivers::new();
    drivers.register(Arc::new(LeafFactory { cancelled: cancelled.clone() }));
    drivers.register(Arc::new(RelayFactory { ended: ended.clone() }));
    drivers.register(Arc::new(Again));
    let hub = Hub::new(drivers, Limits { idle_grace: Duration::from_secs(1), ..Limits::default() });
    Rig { hub, cancelled, ended }
}

fn spec_error(result: Result<Arc<oxrtc_core::Stream>, HubError>) -> String {
    match result {
        Err(HubError::Spec { error, .. }) => error.to_string(),
        Err(other) => panic!("another error: {other}"),
        Ok(_) => panic!("accepted"),
    }
}

#[tokio::test(start_paused = true)]
async fn a_child_runs_the_driver_of_its_scheme_and_feeds_the_parent_s_sink() {
    let rig = rig();
    let stream = rig.hub.upsert("cam", &["relay:leaf:ok"]).unwrap();
    let mut viewer = stream.subscribe(&Want::all(), ConsumerTag::new("test")).await.unwrap();
    let frame = tokio::time::timeout(Duration::from_secs(5), viewer.recv()).await;
    assert!(matches!(frame, Ok(Ok(_))), "{frame:?}");
}

#[tokio::test(start_paused = true)]
async fn a_child_that_fails_is_the_parent_s_error() {
    let rig = rig();
    let stream = rig.hub.upsert("cam", &["relay:leaf:fail-no picture"]).unwrap();
    let _viewer = stream.subscribe(&Want::all(), ConsumerTag::new("test")).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let ended = rig.ended.lock().unwrap().clone();
    assert!(!ended.is_empty(), "the relay never ran");
    assert_eq!(ended[0], Err(SourceError::Declined("no picture".to_owned())));
}

#[tokio::test(start_paused = true)]
async fn a_cancelled_parent_cancels_its_child() {
    let rig = rig();
    let stream = rig.hub.upsert("cam", &["relay:leaf:ok"]).unwrap();
    let _viewer = stream.subscribe(&Want::all(), ConsumerTag::new("test")).await.unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(!rig.cancelled.load(Ordering::SeqCst));
    // The stream goes away: its source is cancelled, and the child with it.
    assert!(rig.hub.remove("cam"));
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(rig.cancelled.load(Ordering::SeqCst), "the child outlived its parent");
}

#[tokio::test(start_paused = true)]
async fn the_depth_is_bounded() {
    let rig = rig();
    assert_eq!(MAX_CHILD_DEPTH, 3);
    // relay -> relay -> relay -> leaf: three levels of child.
    rig.hub.upsert("ok", &["relay:relay:relay:leaf:x"]).unwrap();
    let why = spec_error(rig.hub.upsert("deep", &["relay:relay:relay:relay:leaf:x"]));
    assert!(why.contains("nest more than 3"), "{why}");
}

#[tokio::test(start_paused = true)]
async fn a_source_that_resolves_to_itself_is_a_cycle() {
    let rig = rig();
    let why = spec_error(rig.hub.upsert("cam", &["again:x"]));
    assert!(why.contains("resolves to itself"), "{why}");
}

#[tokio::test(start_paused = true)]
async fn a_stream_alias_cannot_be_a_child() {
    let rig = rig();
    rig.hub.upsert("other", &["leaf:x"]).unwrap();
    let why = spec_error(rig.hub.upsert("cam", &["relay:stream:other"]));
    assert!(why.contains("cannot be the address of a source"), "{why}");
}

#[tokio::test(start_paused = true)]
async fn a_scheme_with_no_factory_is_refused_as_for_any_source() {
    let rig = rig();
    // No factory is registered for exec: (the project forbids a shell), so no
    // file can make a child of one.
    let why = spec_error(rig.hub.upsert("cam", &["relay:exec:true"]));
    assert!(why.contains("unsupported source scheme"), "{why}");
}

#[tokio::test(start_paused = true)]
async fn what_a_refusal_says_never_holds_the_spec_s_password() {
    let rig = rig();
    let nested = "relay:relay:relay:relay:rtsp://admin:hunter2@10.0.0.9/cam?token=abc123";
    let why = spec_error(rig.hub.upsert("cam", &[nested]));
    assert!(!why.contains("hunter2") && !why.contains("abc123"), "{why}");
    let ctx = FactoryCtx::new(std::sync::Arc::downgrade(&rig.hub), "cam");
    assert!(!format!("{ctx:?}").contains("hunter2"));
    assert_eq!(ctx.depth(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_child_of_a_stopped_server_is_refused() {
    let rig = rig();
    let ctx = FactoryCtx::new(std::sync::Arc::downgrade(&rig.hub), "cam");
    let spec = SourceSpec::parse("leaf:x").unwrap();
    assert!(ctx.child(&spec).is_ok());
    drop(rig);
    assert!(matches!(ctx.child(&spec), Err(SpecError::Invalid(why)) if why.contains("stopping")));
}
