//! What a source says of its connection: polled when the stream is listed,
//! bounded, and shown through an alias.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use oxrtc_core::info::MAX_DETAIL_TEXT;
use oxrtc_core::{
    BoxFuture, CancellationToken, Codec, ConsumerTag, Drivers, FactoryCtx, Frame, Hub, Limits, ProducerSink,
    SourceDetail, SourceDriver, SourceError, SourceFactory, SourceSpec, SpecError, TrackInfo, Want,
};

/// A driver that publishes frames and reports what it was told to.
struct Reporting {
    said: Arc<Mutex<Option<SourceDetail>>>,
    packets: Arc<AtomicU64>,
}

impl SourceDriver for Reporting {
    fn detail(&self) -> Option<SourceDetail> {
        let mut detail = self.said.lock().unwrap().clone()?;
        detail.packets = self.packets.load(Ordering::Relaxed);
        Some(detail)
    }

    fn run(
        self: Arc<Self>,
        sink: ProducerSink,
        _cancel: CancellationToken,
    ) -> BoxFuture<'static, Result<(), SourceError>> {
        Box::pin(async move {
            sink.set_tracks(vec![TrackInfo::video(Codec::H264)]).unwrap();
            let key = bytes::Bytes::from_static(&[0, 0, 0, 2, 0x65, 0x88]);
            loop {
                let _ = sink.publish(Frame::new(0, 0, true, key.clone()));
                self.packets.fetch_add(1, Ordering::Relaxed);
                tokio::time::sleep(Duration::from_millis(40)).await;
            }
        })
    }
}

struct Factory(Arc<Mutex<Option<SourceDetail>>>);

impl SourceFactory for Factory {
    fn schemes(&self) -> &[&'static str] {
        &["report"]
    }

    fn build(&self, _: &SourceSpec, _: &FactoryCtx) -> Result<Arc<dyn SourceDriver>, SpecError> {
        Ok(Arc::new(Reporting { said: self.0.clone(), packets: Arc::new(AtomicU64::new(0)) }))
    }
}

fn hub(said: &Arc<Mutex<Option<SourceDetail>>>) -> Arc<Hub> {
    let mut drivers = Drivers::new();
    drivers.register(Arc::new(Factory(said.clone())));
    Hub::new(drivers, Limits { idle_grace: Duration::from_secs(1), ..Limits::default() })
}

#[tokio::test(start_paused = true)]
async fn a_source_s_detail_is_polled_into_its_snapshot() {
    let said = Arc::new(Mutex::new(Some(SourceDetail {
        peer: Some("192.168.1.10:554".into()),
        protocol: Some("rtsp+tcp".into()),
        transport: Some("tcp".into()),
        lost: 2,
        jitter_us: 3_000,
        ..SourceDetail::default()
    })));
    let hub = hub(&said);
    let stream = hub.upsert("cam", &["report:x"]).unwrap();
    assert_eq!(stream.snapshot().sources[0].detail.as_ref().map(|d| d.packets), Some(0), "polled, even idle");
    let _viewer = stream.subscribe(&Want::all(), ConsumerTag::new("test")).await.unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;
    let detail = stream.snapshot().sources[0].detail.clone().unwrap();
    assert_eq!(detail.peer.as_deref(), Some("192.168.1.10:554"));
    assert_eq!(detail.protocol.as_deref(), Some("rtsp+tcp"));
    assert_eq!(detail.transport.as_deref(), Some("tcp"));
    assert!(detail.packets >= 40, "{detail:?}");
    assert_eq!((detail.lost, detail.jitter_us), (2, 3_000));
    // The driver stops reporting: the snapshot follows at once.
    *said.lock().unwrap() = None;
    assert_eq!(stream.snapshot().sources[0].detail, None);
}

#[tokio::test(start_paused = true)]
async fn what_a_driver_reports_is_cut_and_stripped_of_control_characters() {
    let said = Arc::new(Mutex::new(Some(SourceDetail {
        peer: Some("a".repeat(10_000)),
        protocol: Some("rtsp\r\nX-Injected: 1".into()),
        transport: Some("t\u{0}".into()),
        ..SourceDetail::default()
    })));
    let hub = hub(&said);
    let stream = hub.upsert("cam", &["report:x"]).unwrap();
    let detail = stream.snapshot().sources[0].detail.clone().unwrap();
    assert_eq!(detail.peer.map(|p| p.chars().count()), Some(MAX_DETAIL_TEXT));
    assert_eq!(detail.protocol.as_deref(), Some("rtsp  X-Injected: 1"));
    assert_eq!(detail.transport.as_deref(), Some("t "));
}

#[tokio::test(start_paused = true)]
async fn an_alias_shows_the_detail_of_the_source_it_reads() {
    let said =
        Arc::new(Mutex::new(Some(SourceDetail { peer: Some("10.0.0.1:554".into()), ..SourceDetail::default() })));
    let hub = hub(&said);
    hub.upsert("cam", &["report:x"]).unwrap();
    let alias = hub.upsert("copy", &["stream:cam"]).unwrap();
    let detail = alias.snapshot().sources[0].detail.clone();
    assert_eq!(detail.and_then(|d| d.peer).as_deref(), Some("10.0.0.1:554"));
}
