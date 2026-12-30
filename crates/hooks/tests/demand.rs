//! `stream.demand` and `stream.undemand` through the real hub and the real
//! engine (HKC2): a reader takes a stream, the engine's endpoint receives the
//! two events in MediaMTX's order with the reason the core gave.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use oxrtc_core::{
    BoxFuture, CancellationToken, Codec, Declared, Drivers, FactoryCtx, Hub, Limits, MediaKind, ProducerSink,
    SourceDriver, SourceError, SourceFactory, SourceSpec, SpecError, Want,
};
use oxrtc_hooks::config::{Endpoint, RawEndpoint};
use oxrtc_hooks::demand::DemandEvents;
use oxrtc_hooks::engine::Engine;
use oxrtc_hooks::section::HooksConfig;
use oxrtc_hooks::transport::{HookReply, HookRequest, Sending, Transport};
use serde_json::Value;

/// A source that declares H.264 and then waits: demand is all it is for.
struct Waiting;

impl SourceDriver for Waiting {
    fn declared(&self) -> Option<Declared> {
        Some(vec![(MediaKind::Video, Codec::H264)])
    }

    fn run(
        self: Arc<Self>,
        _sink: ProducerSink,
        cancel: CancellationToken,
    ) -> BoxFuture<'static, Result<(), SourceError>> {
        Box::pin(async move {
            cancel.cancelled().await;
            Ok(())
        })
    }
}

struct WaitingFactory;

impl SourceFactory for WaitingFactory {
    fn schemes(&self) -> &[&'static str] {
        &["waiting"]
    }

    fn build(&self, _spec: &SourceSpec, _ctx: &FactoryCtx) -> Result<Arc<dyn SourceDriver>, SpecError> {
        Ok(Arc::new(Waiting))
    }
}

/// Records every body the engine sends.
#[derive(Default)]
struct Recorder {
    bodies: Mutex<Vec<Value>>,
}

impl Transport for Recorder {
    fn send<'a>(&'a self, _endpoint: &'a str, request: HookRequest) -> Sending<'a> {
        Box::pin(async move {
            self.bodies.lock().unwrap().push(serde_json::from_slice(&request.body).unwrap());
            Ok(HookReply { status: 200, retry_after: None, excerpt: Vec::new() })
        })
    }
}

fn engine(transport: Arc<Recorder>) -> Engine {
    let raw = RawEndpoint { url: Some("http://127.0.0.1:9/hook".to_owned()), ..RawEndpoint::default() };
    let config = HooksConfig { endpoints: vec![Endpoint::build("sink", raw).unwrap()], ..HooksConfig::default() };
    let env = config.resolve_env(&|_| None).unwrap();
    Engine::start(&config, env, transport, "9.9.9").unwrap()
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let limit = Instant::now() + Duration::from_secs(30);
    while Instant::now() < limit {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("never: {what}");
}

fn kinds(transport: &Recorder) -> Vec<(String, String, String)> {
    transport
        .bodies
        .lock()
        .unwrap()
        .iter()
        .map(|body| {
            (
                body["type"].as_str().unwrap_or_default().to_owned(),
                body["stream"].as_str().unwrap_or_default().to_owned(),
                body["data"]["reason"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect()
}

fn hub(engine: &Engine) -> Arc<Hub> {
    let mut drivers = Drivers::new();
    drivers.register(Arc::new(WaitingFactory));
    let limits = Limits { idle_grace: Duration::from_millis(300), ..Limits::default() };
    let hub = Hub::new(drivers, limits);
    assert!(hub.set_demand_observer(DemandEvents::new(engine.clone())));
    hub
}

#[tokio::test]
async fn a_reader_makes_a_demand_event_and_its_leaving_an_undemand_after_the_grace() {
    let transport = Arc::new(Recorder::default());
    let engine = engine(transport.clone());
    let hub = hub(&engine);
    let stream = hub.upsert("cam", &["waiting:x"]).unwrap();
    let held = stream.preload(&Want::all()).await.unwrap();
    until("the demand event", || kinds(&transport).len() == 1).await;
    assert_eq!(kinds(&transport), [("stream.demand".to_owned(), "cam".to_owned(), String::new())]);
    // Held: nothing more, however long.
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(kinds(&transport).len(), 1);
    let left = Instant::now();
    drop(held);
    until("the undemand event", || kinds(&transport).len() == 2).await;
    assert!(left.elapsed() >= Duration::from_millis(280), "{:?}", left.elapsed());
    assert_eq!(kinds(&transport)[1], ("stream.undemand".to_owned(), "cam".to_owned(), "idle".to_owned()));
}

#[tokio::test]
async fn the_removed_stream_tells_closed() {
    let transport = Arc::new(Recorder::default());
    let engine = engine(transport.clone());
    let hub = hub(&engine);
    let stream = hub.upsert("cam", &["waiting:x"]).unwrap();
    let _held = stream.preload(&Want::all()).await.unwrap();
    assert!(hub.remove("cam"));
    until("both events", || kinds(&transport).len() == 2).await;
    assert_eq!(kinds(&transport)[1], ("stream.undemand".to_owned(), "cam".to_owned(), "closed".to_owned()));
}
