//! A dialect for the tests of this module and of the dialects built on it:
//! it signals as WHEP does in the contract's terms (offer, then the peer's
//! answer) on whatever [`PeerConnector`] it is given, and keeps what it was
//! asked and how often it was closed.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use oxrtc_core::{BoxFuture, PeerConfig, PeerConnector, PeerError};

use super::dialect::{Dialect, DialectRequest, DialectSession, Signalled};

/// What a [`Scripted`] dialect saw.
#[derive(Default)]
pub struct Seen {
    /// The addresses it was asked to connect to.
    pub urls: Mutex<Vec<String>>,
    /// The configs it was handed.
    pub configs: Mutex<Vec<PeerConfig>>,
    /// How many times a session of it was closed.
    pub closed: AtomicUsize,
}

/// WHEP in the contract's terms, with a script.
pub struct Scripted {
    /// What it saw.
    pub seen: Arc<Seen>,
    /// How long a close takes (a peer that does not answer its `DELETE`).
    pub close_takes: Duration,
    /// A failure of the signalling itself.
    pub fail: Option<PeerError>,
    /// Extra fragments it reads.
    pub fragments: &'static [&'static str],
}

impl Scripted {
    /// A dialect that signals, and closes at once.
    pub fn new() -> Self {
        Self { seen: Arc::default(), close_takes: Duration::ZERO, fail: None, fragments: &[] }
    }
}

impl Dialect for Scripted {
    fn name(&self) -> &'static str {
        "scripted"
    }

    fn fragments(&self) -> &'static [&'static str] {
        self.fragments
    }

    fn connect(
        &self,
        request: DialectRequest,
        connector: Arc<dyn PeerConnector>,
    ) -> BoxFuture<'static, Result<Arc<dyn DialectSession>, PeerError>> {
        let seen = self.seen.clone();
        let (close_takes, fail) = (self.close_takes, self.fail.clone());
        Box::pin(async move {
            seen.urls.lock().unwrap_or_else(PoisonError::into_inner).push(request.url.clone());
            seen.configs.lock().unwrap_or_else(PoisonError::into_inner).push(request.config.clone());
            if let Some(error) = fail {
                return Err(error);
            }
            let session = connector.open(request.config.clone(), request.sink.clone(), request.cancel.child_token())?;
            session.offer(&request.options.offer_media()).await?;
            session.accept_answer("v=0\r\n").await?;
            let closed = seen.clone();
            Ok(Arc::new(Signalled::new(session, async move {
                tokio::time::sleep(close_takes).await;
                closed.closed.fetch_add(1, Ordering::SeqCst);
            })) as Arc<dyn DialectSession>)
        })
    }
}

struct Grab(Mutex<Option<tokio::sync::oneshot::Sender<oxrtc_core::ProducerSink>>>);

impl oxrtc_core::SourceDriver for Grab {
    fn run(
        self: Arc<Self>,
        sink: oxrtc_core::ProducerSink,
        cancel: oxrtc_core::CancellationToken,
    ) -> BoxFuture<'static, Result<(), oxrtc_core::SourceError>> {
        Box::pin(async move {
            sink.set_tracks(vec![oxrtc_core::TrackInfo::video(oxrtc_core::Codec::H264)]).unwrap();
            if let Some(tx) = self.0.lock().unwrap_or_else(PoisonError::into_inner).take() {
                let _ = tx.send(sink);
            }
            cancel.cancelled().await;
            Ok(())
        })
    }
}

struct GrabFactory(Mutex<Option<tokio::sync::oneshot::Sender<oxrtc_core::ProducerSink>>>);

impl oxrtc_core::SourceFactory for GrabFactory {
    fn schemes(&self) -> &[&'static str] {
        &["grab"]
    }

    fn build(
        &self,
        _: &oxrtc_core::SourceSpec,
        _: &oxrtc_core::FactoryCtx,
    ) -> Result<Arc<dyn oxrtc_core::SourceDriver>, oxrtc_core::SpecError> {
        Ok(Arc::new(Grab(Mutex::new(self.0.lock().unwrap_or_else(PoisonError::into_inner).take()))))
    }
}

/// A real [`oxrtc_core::ProducerSink`], which only a hub hands out: a stream
/// of a driver that sends its sink here is started by a subscription. Keep
/// the returned values alive as long as the sink is used.
pub async fn sink() -> (oxrtc_core::ProducerSink, Arc<oxrtc_core::Hub>, oxrtc_core::Subscription) {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let mut drivers = oxrtc_core::Drivers::new();
    drivers.register(Arc::new(GrabFactory(Mutex::new(Some(tx)))));
    let hub = oxrtc_core::Hub::new(drivers, oxrtc_core::Limits::default());
    let stream = hub.upsert("grab", &["grab:x"]).unwrap();
    let held = stream.subscribe(&oxrtc_core::Want::all(), oxrtc_core::ConsumerTag::new("test")).await;
    let sink = rx.await.unwrap();
    (sink, hub, held.unwrap())
}
