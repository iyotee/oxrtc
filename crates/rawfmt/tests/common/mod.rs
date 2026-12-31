//! A source that runs the pump over a stream a test hands it, a stub reader,
//! and the hub it is read through.
#![allow(dead_code, missing_docs)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use oxrtc_core::{
    BoxFuture, CancellationToken, Codec, ConsumerTag, Drivers, Event, FactoryCtx, Frame, Hub, Limits, ProducerSink,
    SourceDriver, SourceError, SourceFactory, SourceSpec, SpecError, Subscription, TrackInfo, Want,
};
use oxrtc_rawfmt::{Dating, Format, Pump, PumpSpec, RawError, RawReader, Registry, Unit};
use tokio::io::AsyncRead;

pub type Input = Box<dyn AsyncRead + Send + Unpin>;

/// What a run of the pump ended with.
pub type Outcome = Arc<Mutex<Option<Result<(), SourceError>>>>;

pub struct PumpDriver {
    pub pump: Pump,
    pub spec: PumpSpec,
    input: Mutex<Option<Input>>,
    pub outcome: Outcome,
}

impl SourceDriver for PumpDriver {
    fn run(
        self: Arc<Self>,
        sink: ProducerSink,
        cancel: CancellationToken,
    ) -> BoxFuture<'static, Result<(), SourceError>> {
        Box::pin(async move {
            let Some(input) = self.input.lock().unwrap().take() else { return std::future::pending().await };
            let result = self.pump.run(input, self.spec.clone(), &sink, cancel).await;
            *self.outcome.lock().unwrap() = Some(result.clone());
            match result {
                Ok(()) | Err(SourceError::Ended) => std::future::pending().await,
                Err(error) => Err(error),
            }
        })
    }
}

#[derive(Default)]
pub struct Factory {
    drivers: Mutex<HashMap<String, Arc<PumpDriver>>>,
}

impl Factory {
    pub fn add(&self, name: &str, pump: Pump, spec: PumpSpec, input: Input) -> Outcome {
        let outcome: Outcome = Arc::default();
        let driver = Arc::new(PumpDriver { pump, spec, input: Mutex::new(Some(input)), outcome: outcome.clone() });
        self.drivers.lock().unwrap().insert(name.to_owned(), driver);
        outcome
    }
}

impl SourceFactory for Factory {
    fn schemes(&self) -> &[&'static str] {
        &["raw"]
    }

    fn build(&self, spec: &SourceSpec, _ctx: &FactoryCtx) -> Result<Arc<dyn SourceDriver>, SpecError> {
        let driver = self.drivers.lock().unwrap().get(spec.target()).cloned().ok_or(SpecError::Invalid("no".into()))?;
        Ok(driver)
    }
}

pub fn new_hub(factory: Arc<Factory>) -> Arc<Hub> {
    let mut drivers = Drivers::new();
    drivers.register(factory);
    let limits = Limits {
        idle_grace: Duration::from_secs(60),
        // The real-path tests wait for FFmpeg's first bytes (libx265 on a PC that
        // other builds keep busy takes over 30 s to give them): a bound, not a measure.
        probe_timeout: Duration::from_secs(180),
        connect_timeout: Duration::from_secs(30),
        stall_timeout: Duration::from_secs(60),
        ..Limits::default()
    };
    Hub::new(drivers, limits)
}

pub async fn subscribe(hub: &Arc<Hub>, name: &str) -> Subscription {
    try_subscribe(hub, name).await.expect("the source gave tracks")
}

/// The same, for a test whose source may end in an error before it has any.
pub async fn try_subscribe(hub: &Arc<Hub>, name: &str) -> Option<Subscription> {
    let stream = hub.upsert(name, &[format!("raw:{name}")]).unwrap();
    stream.subscribe(&Want::all(), ConsumerTag::new("test")).await.ok()
}

/// The next frame (and the tracks before it), with the time it came at.
pub async fn next_frame(sub: &mut Subscription) -> (Arc<Frame>, tokio::time::Instant) {
    loop {
        match tokio::time::timeout(Duration::from_secs(120), sub.recv()).await.expect("timeout").expect("ended") {
            Event::Frame { frame, .. } => return (frame, tokio::time::Instant::now()),
            Event::Tracks(_) | Event::Discontinuity => {}
        }
    }
}

/// A reader that makes one H.264 frame of every 100 bytes it is given (one
/// at least), each 40 ms on from the last, and counts what it was given.
pub struct Stub {
    pub seen: Arc<Mutex<Vec<usize>>>,
    pub dating: Dating,
    /// What `RawReader::paced` answers.
    pub paced: bool,
    pub held: usize,
    pub fail_at: Option<usize>,
    pub announced: bool,
    pub frames: i64,
    pub step: i64,
    /// For a stream with B-frames: where frame `n`, decoded at step `n`, is
    /// shown (in steps).
    pub shown: Option<fn(i64) -> i64>,
    /// Every byte the reader was given, when a test wants them.
    pub sink: Option<Arc<Mutex<Vec<u8>>>>,
}

impl Stub {
    pub fn new() -> Self {
        Self {
            seen: Arc::default(),
            dating: Dating::Arrival,
            paced: false,
            held: 0,
            fail_at: None,
            announced: false,
            frames: 0,
            step: 3600,
            shown: None,
            sink: None,
        }
    }
}

impl RawReader for Stub {
    fn push(&mut self, data: &[u8], out: &mut Vec<Unit>) -> Result<(), RawError> {
        let mut seen = self.seen.lock().unwrap();
        seen.push(data.len());
        let pushes = seen.len();
        drop(seen);
        if let Some(sink) = &self.sink {
            sink.lock().unwrap().extend_from_slice(data);
        }
        if !self.announced {
            self.announced = true;
            out.push(Unit::Tracks(vec![TrackInfo::video(Codec::H264)]));
        }
        // One frame per 100 bytes (at least one a push), so that a test's count
        // does not depend on how the reads happened to be cut.
        for _ in 0..(data.len() / 100).max(1) {
            let shown = self.shown.map_or(self.frames, |shown| shown(self.frames));
            let frame =
                Frame::new(0, shown * self.step, self.frames == 0, Bytes::from_static(&[0, 0, 0, 2, 0x65, 0x88]));
            out.push(Unit::Frame(frame.decoded_at(self.frames * self.step)));
            self.frames += 1;
        }
        if self.fail_at == Some(pushes) {
            return Err(RawError::Protocol("the stub gave up".into()));
        }
        Ok(())
    }

    fn held(&self) -> usize {
        self.held
    }

    fn dating(&self) -> Dating {
        self.dating
    }

    fn paced(&self) -> bool {
        self.paced
    }
}

/// A registry whose H.264 reader is [`Stub`] (built by `make`).
pub fn registry(make: impl Fn() -> Stub + Send + Sync + 'static) -> Arc<Registry> {
    registry_for(&["h264"], make)
}

/// The same with the stub as the reader of every family named.
pub fn registry_for(families: &[&'static str], make: impl Fn() -> Stub + Send + Sync + 'static) -> Arc<Registry> {
    let make = Arc::new(make);
    let mut registry = Registry::empty();
    for family in families {
        let make = make.clone();
        registry.register(family, Arc::new(move |_: &Format, _| Ok(Box::new(make()) as Box<dyn RawReader>)));
    }
    Arc::new(registry)
}

/// A TCP port nothing holds on 127.0.0.1, for an FFmpeg to listen on. It is let
/// go before it is used, so it comes from below the ports the system hands out
/// by itself (Linux from 32768, Windows from 49152): one of those is taken by a
/// neighbour in between, or by the very dial that waits for FFmpeg, which then
/// is connected to itself and reads nothing for ever. Each process starts at
/// its own place, and never gives the same one twice.
pub fn free_port() -> u16 {
    const PORTS: u32 = 12_000;
    static DRAWS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let start = std::process::id().wrapping_mul(97);
    for _ in 0..PORTS {
        let draw = DRAWS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let port = 20_000 + u16::try_from(start.wrapping_add(draw) % PORTS).unwrap();
        if std::net::TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
    panic!("no free TCP port between 20000 and 32000");
}

/// What a pump on a socket FFmpeg serves gave.
pub struct Served {
    /// The frames a subscriber of the stream got.
    pub frames: Vec<(i64, Bytes)>,
    /// How long the first one took.
    pub first: Duration,
    /// How the source ended.
    pub result: Result<(), SourceError>,
    /// The frames the pump published.
    pub published: u64,
}

/// Runs a pump on a TCP socket an FFmpeg started with `args` (its input and
/// its output form, not its address) listens on and writes to, to the end.
pub async fn served(ffmpeg: &std::path::Path, args: &[&str], format: Option<Format>) -> Served {
    let port = free_port();
    let url = format!("tcp://127.0.0.1:{port}?listen=1");
    let mut all = vec!["-hide_banner", "-loglevel", "error"];
    all.extend_from_slice(args);
    all.extend_from_slice(&["-y", &url]);
    let mut child = tokio::process::Command::new(ffmpeg)
        .args(&all)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let waiting = tokio::time::Instant::now();
    let socket = loop {
        match tokio::net::TcpStream::connect(("127.0.0.1", port)).await {
            Ok(socket) => break socket,
            Err(_) if waiting.elapsed() < Duration::from_secs(60) => {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            Err(error) => panic!("FFmpeg never listened on {port}: {error}"),
        }
    };
    let pump = Pump::new(Arc::new(Registry::builtin()));
    let factory = Arc::new(Factory::default());
    let spec = PumpSpec { stall: Duration::from_secs(90), format, ..PumpSpec::default() };
    let counters = pump.counters().clone();
    let outcome = factory.add("served", pump, spec, Box::new(socket));
    let hub = new_hub(factory);
    let started = tokio::time::Instant::now();
    let mut sub = subscribe(&hub, "served").await;
    let (mut frames, mut first) = (Vec::new(), None);
    let result = loop {
        let ended = outcome.lock().unwrap().clone();
        if let Some(result) = ended {
            while let Ok(Ok(Event::Frame { frame, .. })) =
                tokio::time::timeout(Duration::from_millis(200), sub.recv()).await
            {
                frames.push((frame.pts, frame.data.clone()));
            }
            break result;
        }
        if let Ok(Ok(Event::Frame { frame, .. })) = tokio::time::timeout(Duration::from_millis(50), sub.recv()).await {
            first.get_or_insert(started.elapsed());
            frames.push((frame.pts, frame.data.clone()));
        }
    };
    let _ = child.wait().await;
    Served { frames, first: first.unwrap_or_default(), result, published: counters.stats().frames }
}
