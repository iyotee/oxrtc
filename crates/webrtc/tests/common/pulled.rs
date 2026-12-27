//! The reading side of a pulled stream: a stream whose only source hands its
//! sink out, so that a test gives the sink to the engine under test and
//! subscribes as a consumer of the pulled source would.
#![allow(dead_code, missing_docs)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::sync::{Arc, Mutex};

use oxrtc_core::peer::PeerConfig;
use oxrtc_core::want::Want;
use oxrtc_core::{
    BoxFuture, CancellationToken, ConsumerTag, Drivers, FactoryCtx, Hub, Limits, ProducerSink, SourceDriver,
    SourceError, SourceFactory, SourceSpec, SpecError, Stream, Subscription,
};
use tokio::sync::mpsc;

use super::WAIT;

struct Handout(mpsc::UnboundedSender<ProducerSink>);

impl SourceDriver for Handout {
    fn run(
        self: Arc<Self>,
        sink: ProducerSink,
        cancel: CancellationToken,
    ) -> BoxFuture<'static, Result<(), SourceError>> {
        Box::pin(async move {
            let _ = self.0.send(sink);
            cancel.cancelled().await;
            Ok(())
        })
    }
}

struct HandoutFactory(Mutex<Option<mpsc::UnboundedSender<ProducerSink>>>);

impl SourceFactory for HandoutFactory {
    fn schemes(&self) -> &[&'static str] {
        &["handout"]
    }

    fn build(&self, _spec: &SourceSpec, _ctx: &FactoryCtx) -> Result<Arc<dyn SourceDriver>, SpecError> {
        Ok(Arc::new(Handout(self.0.lock().unwrap().clone().unwrap())))
    }
}

pub struct Pulled {
    pub _hub: Arc<Hub>,
    pub stream: Arc<Stream>,
    pub sink: ProducerSink,
    pub subscription: tokio::task::JoinHandle<Subscription>,
}

/// Starts the stream `name`, subscribes to it and waits for its source to be
/// given a sink.
pub async fn pulled(name: &str) -> Pulled {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut drivers = Drivers::new();
    drivers.register(Arc::new(HandoutFactory(Mutex::new(Some(tx)))));
    let hub = Hub::new(drivers, Limits::default());
    let stream = hub.upsert(name, &["handout:x"]).unwrap();
    let subscribing = stream.clone();
    let subscription =
        tokio::spawn(async move { subscribing.subscribe(&Want::all(), ConsumerTag::new("pull-test")).await.unwrap() });
    let sink = tokio::time::timeout(WAIT, rx.recv()).await.expect("the source starts").unwrap();
    Pulled { _hub: hub, stream, sink, subscription }
}

/// A config for a pull whose signalling host is this machine.
pub fn loopback_config() -> PeerConfig {
    let mut config = PeerConfig::default();
    config.address_filters.allow_loopback = true;
    config.signalling_ip = Some(std::net::Ipv4Addr::LOCALHOST.into());
    config
}
