//! A `ProducerSink` in a unit test: a stream whose only source hands its sink
//! out and waits, held open by a preload.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::sync::{Arc, Mutex};

use oxrtc_core::want::Want;
use oxrtc_core::{
    BoxFuture, CancellationToken, Drivers, FactoryCtx, Hub, Limits, ProducerSink, SourceDriver, SourceError,
    SourceFactory, SourceSpec, SpecError, Stream,
};
use tokio::sync::mpsc;

struct Handout {
    sinks: mpsc::UnboundedSender<ProducerSink>,
}

impl SourceDriver for Handout {
    fn run(
        self: Arc<Self>,
        sink: ProducerSink,
        cancel: CancellationToken,
    ) -> BoxFuture<'static, Result<(), SourceError>> {
        Box::pin(async move {
            let _ = self.sinks.send(sink);
            cancel.cancelled().await;
            Ok(())
        })
    }
}

struct Factory(Mutex<Option<mpsc::UnboundedSender<ProducerSink>>>);

impl SourceFactory for Factory {
    fn schemes(&self) -> &[&'static str] {
        &["handout"]
    }

    fn build(&self, _spec: &SourceSpec, _ctx: &FactoryCtx) -> Result<Arc<dyn SourceDriver>, SpecError> {
        let sinks = self.0.lock().unwrap().clone().expect("the factory builds once");
        Ok(Arc::new(Handout { sinks }))
    }
}

/// A stream, the sink its source was given, and what keeps the source running.
pub(crate) struct Capture {
    _hub: Arc<Hub>,
    _stream: Arc<Stream>,
    pub(crate) sink: ProducerSink,
    hold: CancellationToken,
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.hold.cancel();
    }
}

/// Starts a stream called `name` and waits for its source to be handed a sink.
pub(crate) async fn capture(name: &str) -> Capture {
    capture_with(name, Limits::default()).await
}

/// [`capture`] with the hub's limits chosen.
pub(crate) async fn capture_with(name: &str, limits: Limits) -> Capture {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut drivers = Drivers::new();
    drivers.register(Arc::new(Factory(Mutex::new(Some(tx)))));
    let hub = Hub::new(drivers, limits);
    let stream = hub.upsert(name, &["handout:x"]).unwrap();
    let hold = CancellationToken::new();
    {
        let (stream, hold) = (stream.clone(), hold.clone());
        // The preload keeps the source running while the test holds it.
        tokio::spawn(async move {
            let _preload = stream.preload(&Want::all()).await;
            hold.cancelled().await;
        });
    }
    let sink = tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
        .await
        .expect("the source starts")
        .expect("a sink");
    Capture { _hub: hub, _stream: stream, sink, hold }
}
