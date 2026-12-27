//! A slate maker of numbered frames, and sources that fail in a chosen way, for
//! the tests of the slate's triggers (F24A2).
#![allow(dead_code, missing_docs)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use oxrtc_core::{
    BoxFuture, CancellationToken, Codec, Drivers, Event, FactoryCtx, GapCause, GapConfig, GapError, GapFrame, GapMaker,
    GapRequest, GapRun, Hub, Limits, MediaKind, ProducerSink, SourceDriver, SourceError, SourceFactory, SourceSpec,
    SpecError, Subscription, TrackInfo,
};
use tokio::time::Instant;

/// The mark a slate frame's payload ends with; the fake sources' frames end
/// with 0x88 or 0x9a.
pub const SLATE_MARK: u8 = 0xAA;
pub const PERIOD: Duration = Duration::from_millis(100);

/// Makes a slate of one picture every 100 ms, a keyframe every ten.
#[derive(Default)]
pub struct Maker {
    pub requests: Mutex<Vec<GapRequest>>,
    pub updates: Arc<Mutex<Vec<GapCause>>>,
    /// Generators alive now.
    pub alive: Arc<AtomicUsize>,
    pub refuse: AtomicBool,
    pub unsupported: Mutex<Vec<Codec>>,
}

impl Maker {
    pub fn opened(&self) -> usize {
        self.requests.lock().unwrap().len()
    }
    pub fn alive(&self) -> usize {
        self.alive.load(Ordering::SeqCst)
    }
    pub fn causes(&self) -> Vec<GapCause> {
        self.requests.lock().unwrap().iter().map(|r| r.cause).collect()
    }
}

impl GapMaker for Maker {
    fn supports(&self, codec: Codec) -> bool {
        codec.kind() == MediaKind::Video && !self.unsupported.lock().unwrap().contains(&codec)
    }

    fn open(&self, request: &GapRequest) -> Result<Box<dyn GapRun>, GapError> {
        self.requests.lock().unwrap().push(request.clone());
        if self.refuse.load(Ordering::SeqCst) {
            return Err(GapError::Failed("the maker refuses".into()));
        }
        self.alive.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(Run {
            tracks: request.shape.clone(),
            next: 0,
            updates: self.updates.clone(),
            alive: self.alive.clone(),
        }))
    }
}

struct Run {
    tracks: Vec<TrackInfo>,
    next: u64,
    updates: Arc<Mutex<Vec<GapCause>>>,
    alive: Arc<AtomicUsize>,
}

impl Drop for Run {
    fn drop(&mut self) {
        self.alive.fetch_sub(1, Ordering::SeqCst);
    }
}

impl GapRun for Run {
    fn tracks(&self) -> Vec<TrackInfo> {
        self.tracks.clone()
    }

    fn poll(&mut self, elapsed: Duration, out: &mut Vec<GapFrame>) {
        while PERIOD * u32::try_from(self.next).unwrap() <= elapsed {
            let key = self.next.is_multiple_of(10);
            let nal = if key { 0x65 } else { 0x41 };
            out.push(GapFrame {
                track: 0,
                pts: i64::try_from(self.next).unwrap() * 9_000,
                keyframe: key,
                data: Bytes::from(vec![0, 0, 0, 2, nal, SLATE_MARK]),
            });
            self.next += 1;
        }
    }

    fn next_due(&self) -> Duration {
        PERIOD * u32::try_from(self.next).unwrap()
    }

    fn update(&mut self, cause: GapCause, _now: SystemTime) {
        self.updates.lock().unwrap().push(cause);
    }
}

/// `dead:unreach`, `dead:auth`, `dead:declined`, `dead:unsupported`: a source
/// every attempt of which fails that way at once.
pub struct DeadFactory;

struct Dead(SourceError);

impl SourceFactory for DeadFactory {
    fn schemes(&self) -> &[&'static str] {
        &["dead"]
    }

    fn build(&self, spec: &SourceSpec, _ctx: &FactoryCtx) -> Result<Arc<dyn SourceDriver>, SpecError> {
        let error = match spec.target() {
            "auth" => SourceError::Auth,
            "declined" => SourceError::Declined("no such stream".into()),
            "unsupported" => SourceError::Unsupported("a codec this build cannot read".into()),
            _ => SourceError::Unreachable("connection refused".into()),
        };
        Ok(Arc::new(Dead(error)))
    }
}

impl SourceDriver for Dead {
    fn cheap_attempts(&self) -> bool {
        true
    }

    fn run(
        self: Arc<Self>,
        _sink: ProducerSink,
        _cancel: CancellationToken,
    ) -> BoxFuture<'static, Result<(), SourceError>> {
        Box::pin(async move { Err(self.0.clone()) })
    }
}

pub fn gap_hub(factory: Arc<super::FakeFactory>, limits: Limits) -> (Arc<Hub>, Arc<Maker>) {
    let mut drivers = Drivers::new();
    drivers.register(factory);
    drivers.register(Arc::new(DeadFactory));
    let hub = Hub::new(drivers, limits);
    let maker = Arc::new(Maker::default());
    assert!(hub.set_gap_maker(maker.clone()));
    (hub, maker)
}

/// A configuration with the thresholds given in milliseconds and no minimum.
pub fn config(connect_ms: u64, after_ms: u64) -> GapConfig {
    GapConfig {
        connect: Duration::from_millis(connect_ms),
        after: Duration::from_millis(after_ms),
        min_slate: Duration::ZERO,
        ..GapConfig::default()
    }
}

/// What a reader saw, when (since `start`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ev {
    Tracks,
    Slate(bool),
    Live(bool),
    Discontinuity,
}

pub async fn watch(sub: &mut Subscription, start: Instant, span: Duration) -> Vec<(Duration, Ev)> {
    let end = Instant::now() + span;
    let mut out = Vec::new();
    while let Ok(Ok(event)) = tokio::time::timeout_at(end, sub.recv()).await {
        let at = start.elapsed();
        out.push((
            at,
            match event {
                Event::Tracks(_) => Ev::Tracks,
                Event::Discontinuity => Ev::Discontinuity,
                Event::Frame { frame, .. } if frame.data.last() == Some(&SLATE_MARK) => Ev::Slate(frame.keyframe),
                Event::Frame { frame, .. } => Ev::Live(frame.keyframe),
            },
        ));
    }
    out
}

pub fn first(events: &[(Duration, Ev)], wanted: impl Fn(&Ev) -> bool) -> Option<Duration> {
    events.iter().find(|(_, ev)| wanted(ev)).map(|(at, _)| *at)
}

pub fn last(events: &[(Duration, Ev)], wanted: impl Fn(&Ev) -> bool) -> Option<Duration> {
    events.iter().rev().find(|(_, ev)| wanted(ev)).map(|(at, _)| *at)
}

pub fn is_slate(ev: &Ev) -> bool {
    matches!(ev, Ev::Slate(_))
}

pub fn is_live(ev: &Ev) -> bool {
    matches!(ev, Ev::Live(_))
}
