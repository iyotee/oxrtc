//! A speaker in memory, a source driver that has it, and the conformance suite
//! every speaker of every protocol runs (the `testing` feature).
//!
//! `FakeSpeaker` records what reaches it and can be told to stall, to hang
//! its open, to fail it or to hang up; `SpeakerFactory` makes streams out of
//! such speakers (`speaker:<name>`); [`conformance`] takes a function that makes
//! a [`SpeakerFixture`] (a talker and the means to look at the speaker's end of
//! it: for the RTSP talker, a stand-in camera) and checks the contract of
//! [`crate::talk`].

// Test support: a check that fails panics, naming what it checked.
#![allow(clippy::panic, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::sync::Notify;
use tokio::time::{sleep, timeout};
use tokio_util::sync::CancellationToken;

use crate::channel::ProducerSink;
use crate::driver::{BoxFuture, Drivers, FactoryCtx, SourceDriver, SourceError, SourceFactory};
use crate::error::SpecError;
use crate::hub::Hub;
use crate::limits::Limits;
use crate::spec::SourceSpec;
use crate::stream::{ConsumerTag, Stream};
use crate::talk::{TalkError, TalkFormat, TalkFrame, TalkOpen, TalkWant, Talker};
use crate::talk_line::TalkLine;

/// A talker and the means to look at the speaker it talks to. What a
/// conformance run needs from a speaker; the optional switches default to
/// "cannot", and the checks that need one are skipped (and say so).
pub trait SpeakerFixture: Send + Sync + 'static {
    /// The talker under test.
    fn talker(&self) -> Arc<dyn Talker>;

    /// What the speaker takes: what [`Talker::formats`] must return.
    fn offered(&self) -> Vec<TalkFormat>;

    /// Frames the speaker has received, over all sessions.
    fn received(&self) -> Vec<TalkFrame>;

    /// Sessions open at the speaker now.
    fn sessions_open(&self) -> usize;

    /// Sessions the speaker has seen, ever.
    fn sessions_started(&self) -> usize;

    /// Times the speaker was asked what it takes (the probe's cost).
    fn probes(&self) -> usize;

    /// The speaker stops reading its line (or lets it back up): `true` when
    /// it can.
    fn stall(&self, _stalled: bool) -> bool {
        false
    }

    /// The next open never answers: `true` when the speaker can.
    fn hang_next_open(&self) -> bool {
        false
    }

    /// The next open fails with `error`: `true` when the speaker can.
    fn fail_next_open(&self, _error: TalkError) -> bool {
        false
    }

    /// The speaker hangs up on its open sessions: `true` when it can.
    fn hang_up(&self) -> bool {
        false
    }
}

#[derive(Default)]
struct Shared {
    probes: AtomicUsize,
    started: AtomicUsize,
    open: AtomicUsize,
    stalled: AtomicBool,
    hang_open: AtomicBool,
    fail_open: Mutex<Option<TalkError>>,
    received: Mutex<Vec<TalkFrame>>,
    formats_seen: Mutex<Vec<TalkFormat>>,
    hangup: Notify,
    hangup_epoch: AtomicUsize,
    probe_delay: Mutex<Duration>,
}

struct OpenGuard(Arc<Shared>);

impl Drop for OpenGuard {
    fn drop(&mut self) {
        self.0.open.fetch_sub(1, Ordering::SeqCst);
    }
}

/// A speaker that lives in memory.
pub struct FakeSpeaker {
    formats: Mutex<Result<Vec<TalkFormat>, TalkError>>,
    shared: Arc<Shared>,
}

impl FakeSpeaker {
    /// A speaker that takes `formats`, in that order.
    pub fn new(formats: Vec<TalkFormat>) -> Arc<Self> {
        Arc::new(Self { formats: Mutex::new(Ok(formats)), shared: Arc::default() })
    }

    /// A camera with no speaker: every probe says so.
    pub fn without_speaker() -> Arc<Self> {
        Arc::new(Self {
            formats: Mutex::new(Err(TalkError::NoSpeaker("the camera offers no backchannel".to_owned()))),
            shared: Arc::default(),
        })
    }

    /// What the next probes answer.
    pub fn set_formats(&self, formats: Result<Vec<TalkFormat>, TalkError>) {
        *self.formats.lock().unwrap_or_else(PoisonError::into_inner) = formats;
    }

    /// How long a probe takes.
    pub fn set_probe_delay(&self, delay: Duration) {
        *self.shared.probe_delay.lock().unwrap_or_else(PoisonError::into_inner) = delay;
    }

    /// The formats the opens asked for, in order.
    pub fn opened_formats(&self) -> Vec<TalkFormat> {
        self.shared.formats_seen.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Opens that have begun (an open that hung counts).
    pub fn opens(&self) -> usize {
        self.shared.formats_seen.lock().unwrap_or_else(PoisonError::into_inner).len()
    }
}

impl Talker for FakeSpeaker {
    fn formats(&self, cancel: CancellationToken) -> BoxFuture<'static, Result<Vec<TalkFormat>, TalkError>> {
        let answer = self.formats.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let shared = self.shared.clone();
        Box::pin(async move {
            shared.probes.fetch_add(1, Ordering::SeqCst);
            let delay = *shared.probe_delay.lock().unwrap_or_else(PoisonError::into_inner);
            if !delay.is_zero() {
                tokio::select! {
                    () = cancel.cancelled() => return Err(TalkError::Stopped),
                    () = sleep(delay) => {}
                }
            }
            answer
        })
    }

    fn open(&self, format: TalkFormat, open: TalkOpen) -> BoxFuture<'static, Result<TalkLine, TalkError>> {
        let shared = self.shared.clone();
        shared.formats_seen.lock().unwrap_or_else(PoisonError::into_inner).push(format);
        Box::pin(async move {
            if shared.hang_open.swap(false, Ordering::SeqCst) {
                open.cancel.cancelled().await;
                return Err(TalkError::Stopped);
            }
            if let Some(error) = shared.fail_open.lock().unwrap_or_else(PoisonError::into_inner).take() {
                return Err(error);
            }
            let (line, receiver) = open.line();
            shared.started.fetch_add(1, Ordering::SeqCst);
            shared.open.fetch_add(1, Ordering::SeqCst);
            let guard = OpenGuard(shared.clone());
            let epoch = shared.hangup_epoch.load(Ordering::SeqCst);
            let cancel = open.cancel;
            tokio::spawn(async move {
                let _guard = guard;
                loop {
                    if shared.hangup_epoch.load(Ordering::SeqCst) != epoch {
                        receiver.end(TalkError::Unreachable("the speaker hung up".to_owned()));
                        return;
                    }
                    if shared.stalled.load(Ordering::SeqCst) {
                        tokio::select! {
                            () = cancel.cancelled() => return,
                            () = shared.hangup.notified() => {}
                            () = sleep(Duration::from_millis(5)) => {}
                        }
                        continue;
                    }
                    tokio::select! {
                        () = cancel.cancelled() => return,
                        () = shared.hangup.notified() => {}
                        frame = receiver.recv() => match frame {
                            Some(frame) => shared.received.lock().unwrap_or_else(PoisonError::into_inner).push(frame),
                            None => return,
                        },
                    }
                }
            });
            Ok(line)
        })
    }
}

impl SpeakerFixture for FakeSpeaker {
    fn talker(&self) -> Arc<dyn Talker> {
        // A clone of the speaker's state behind a fresh talker handle.
        Arc::new(Self {
            formats: Mutex::new(self.formats.lock().unwrap_or_else(PoisonError::into_inner).clone()),
            shared: self.shared.clone(),
        })
    }

    fn offered(&self) -> Vec<TalkFormat> {
        self.formats.lock().unwrap_or_else(PoisonError::into_inner).clone().unwrap_or_default()
    }

    fn received(&self) -> Vec<TalkFrame> {
        self.shared.received.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn sessions_open(&self) -> usize {
        self.shared.open.load(Ordering::SeqCst)
    }

    fn sessions_started(&self) -> usize {
        self.shared.started.load(Ordering::SeqCst)
    }

    fn probes(&self) -> usize {
        self.shared.probes.load(Ordering::SeqCst)
    }

    fn stall(&self, stalled: bool) -> bool {
        self.shared.stalled.store(stalled, Ordering::SeqCst);
        true
    }

    fn hang_next_open(&self) -> bool {
        self.shared.hang_open.store(true, Ordering::SeqCst);
        true
    }

    fn fail_next_open(&self, error: TalkError) -> bool {
        *self.shared.fail_open.lock().unwrap_or_else(PoisonError::into_inner) = Some(error);
        true
    }

    fn hang_up(&self) -> bool {
        self.shared.hangup_epoch.fetch_add(1, Ordering::SeqCst);
        self.shared.hangup.notify_waiters();
        true
    }
}

/// A source driver that has a speaker and publishes nothing.
pub struct SpeakerDriver(Arc<dyn Talker>);

impl SpeakerDriver {
    /// A driver whose speaker is `talker`.
    pub fn new(talker: Arc<dyn Talker>) -> Self {
        Self(talker)
    }
}

impl SourceDriver for SpeakerDriver {
    fn talker(&self) -> Option<Arc<dyn Talker>> {
        Some(self.0.clone())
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

/// Sources `speaker:<name>`: each name is a talker registered with [`Self::add`].
#[derive(Default)]
pub struct SpeakerFactory {
    talkers: Mutex<HashMap<String, Arc<dyn Talker>>>,
}

impl SpeakerFactory {
    /// Registers `talker` as `speaker:<name>`.
    pub fn add(&self, name: &str, talker: Arc<dyn Talker>) {
        self.talkers.lock().unwrap_or_else(PoisonError::into_inner).insert(name.to_owned(), talker);
    }

    /// A hub whose only scheme is `speaker` (and `factory` registered in it).
    pub fn hub(factory: Arc<Self>, limits: Limits) -> Arc<Hub> {
        let mut drivers = Drivers::new();
        drivers.register(factory);
        Hub::new(drivers, limits)
    }
}

impl SourceFactory for SpeakerFactory {
    fn schemes(&self) -> &[&'static str] {
        &["speaker"]
    }

    fn build(&self, spec: &SourceSpec, _ctx: &FactoryCtx) -> Result<Arc<dyn SourceDriver>, SpecError> {
        let talker = self
            .talkers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(spec.target())
            .cloned()
            .ok_or_else(|| SpecError::Invalid("no such speaker".to_owned()))?;
        Ok(Arc::new(SpeakerDriver::new(talker)))
    }
}

/// One frame of `format`, `n` of them: 20 ms of silence each.
pub fn frames(format: &TalkFormat, n: usize) -> Vec<TalkFrame> {
    let step = i64::from(format.clock_rate) / 50;
    let len = usize::try_from(step).unwrap_or(160).max(1);
    (0..n).map(|i| TalkFrame::new(step * i64::try_from(i).unwrap_or(0), vec![0xd5; len])).collect()
}

/// Waits (up to `within`) until `check` holds.
pub async fn eventually(within: Duration, mut check: impl FnMut() -> bool) -> bool {
    let end = tokio::time::Instant::now() + within;
    while tokio::time::Instant::now() < end {
        if check() {
            return true;
        }
        sleep(Duration::from_millis(10)).await;
    }
    check()
}

fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.talk.open_timeout = Duration::from_secs(2);
    limits.talk.idle_timeout = Duration::from_secs(60);
    limits
}

/// Checks the contract of [`crate::talk`] on a speaker: `make` gives a fresh
/// fixture for each check. Panics (it is a test) naming the check that
/// failed. Checks that need a switch the fixture lacks are skipped.
///
/// The checks: the probe lists what the speaker offers and is cached; a line
/// carries what is sent, in order, in the format that was asked; dropping the
/// handle ends the session within a second; a newer line takes the speaker
/// over (and `takeover=refuse` refuses it); a speaker that stops reading
/// costs the sender nothing and the line stays bounded; a failing open leaves
/// no line, no session and no count; an open that hangs is abandoned at the
/// open timeout and one that is cancelled ends within a second; a speaker
/// that hangs up ends the line.
pub async fn conformance<F: Fn() -> Arc<dyn SpeakerFixture>>(make: F) {
    probe_is_cached(&*make()).await;
    a_line_carries_frames_in_order(&*make()).await;
    dropping_the_handle_ends_the_session(&*make()).await;
    a_newer_line_takes_over(&*make()).await;
    a_stalled_speaker_bounds_the_line(&*make()).await;
    a_failing_open_leaves_nothing(&*make()).await;
    an_open_that_hangs_is_abandoned(&*make()).await;
    a_hanging_up_speaker_ends_the_line(&*make()).await;
}

fn hub_of(fixture: &dyn SpeakerFixture, limits: Limits) -> (Arc<Hub>, Arc<Stream>) {
    let factory = Arc::new(SpeakerFactory::default());
    factory.add("cam", fixture.talker());
    let hub = SpeakerFactory::hub(factory, limits);
    let stream = hub.upsert("cam", &["speaker:cam"]).unwrap_or_else(|e| panic!("stream: {e}"));
    (hub, stream)
}

fn wants(fixture: &dyn SpeakerFixture) -> TalkWant {
    TalkWant::live(fixture.offered().into_iter().take(1).collect())
}

async fn probe_is_cached(fixture: &dyn SpeakerFixture) {
    let (_hub, stream) = hub_of(fixture, limits());
    let first = stream.talk_formats(CancellationToken::new()).await;
    assert_eq!(first.len(), 1, "conformance: one source, one probe result");
    let got = first[0].formats.clone().unwrap_or_else(|e| panic!("conformance: the probe failed: {e}"));
    let names = |formats: &[TalkFormat]| formats.iter().map(TalkFormat::name).collect::<Vec<_>>();
    assert_eq!(
        names(&got),
        names(&fixture.offered()),
        "conformance: the probe lists what the speaker offers, in its order"
    );
    let asked = fixture.probes();
    let again = stream.talk_formats(CancellationToken::new()).await;
    assert_eq!(again.len(), 1);
    assert_eq!(fixture.probes(), asked, "conformance: the second probe is answered from the cache");
}

async fn a_line_carries_frames_in_order(fixture: &dyn SpeakerFixture) {
    let (_hub, stream) = hub_of(fixture, limits());
    let want = wants(fixture);
    let format = want.inputs.first().cloned().unwrap_or_else(|| panic!("conformance: the speaker offers nothing"));
    let handle = stream
        .open_talk(want, ConsumerTag::new("test"))
        .await
        .unwrap_or_else(|e| panic!("conformance: the line did not open: {e}"));
    assert_eq!(handle.speaker_format().name(), format.name(), "conformance: the line opens in the format asked");
    let sent = frames(&format, 10);
    for frame in &sent {
        handle.send(frame.clone()).unwrap_or_else(|e| panic!("conformance: send: {e}"));
    }
    assert!(
        eventually(Duration::from_secs(5), || fixture.received().len() >= sent.len()).await,
        "conformance: the ten frames reach the speaker, got {}",
        fixture.received().len()
    );
    let pts: Vec<i64> = fixture.received().iter().map(|f| f.pts).collect();
    let want_pts: Vec<i64> = sent.iter().map(|f| f.pts).collect();
    assert_eq!(pts, want_pts, "conformance: frames arrive in order");
}

async fn dropping_the_handle_ends_the_session(fixture: &dyn SpeakerFixture) {
    let (hub, stream) = hub_of(fixture, limits());
    let handle = stream
        .open_talk(wants(fixture), ConsumerTag::new("test"))
        .await
        .unwrap_or_else(|e| panic!("conformance: the line did not open: {e}"));
    assert_eq!(hub.talk_lines(), 1);
    assert!(
        eventually(Duration::from_secs(2), || fixture.sessions_open() == 1).await,
        "conformance: one session is open at the speaker"
    );
    drop(handle);
    assert!(
        eventually(Duration::from_secs(1), || fixture.sessions_open() == 0).await,
        "conformance: the session ends within a second of the handle's drop"
    );
    assert_eq!(hub.talk_lines(), 0, "conformance: the line's place is given back");
}

async fn a_newer_line_takes_over(fixture: &dyn SpeakerFixture) {
    let (hub, stream) = hub_of(fixture, limits());
    let old = stream
        .open_talk(wants(fixture), ConsumerTag::new("test"))
        .await
        .unwrap_or_else(|e| panic!("conformance: the line did not open: {e}"));
    let new = stream
        .open_talk(wants(fixture), ConsumerTag::new("test"))
        .await
        .unwrap_or_else(|e| panic!("conformance: the newer line did not open: {e}"));
    assert_eq!(old.ended().await, TalkError::TakenOver, "conformance: the older line ends taken over");
    assert_eq!(hub.talk_lines(), 1, "conformance: one line holds the speaker");
    assert!(
        eventually(Duration::from_secs(2), || fixture.sessions_open() == 1).await,
        "conformance: the older session is closed, the newer one is open"
    );
    let refused = stream
        .open_talk(
            TalkWant { takeover: Some(crate::talk::TalkTakeover::Refuse), ..wants(fixture) },
            ConsumerTag::new("test"),
        )
        .await;
    assert!(matches!(refused, Err(TalkError::Busy(_))), "conformance: takeover=refuse answers Busy, got {refused:?}");
    assert!(new.end_reason().is_none(), "conformance: the refused request did not end the line that holds the speaker");
}

async fn a_stalled_speaker_bounds_the_line(fixture: &dyn SpeakerFixture) {
    if !fixture.stall(true) {
        return;
    }
    let mut limits = limits();
    limits.talk.queue.max_bytes = 4 * 1024;
    let (_hub, stream) = hub_of(fixture, limits);
    let want = wants(fixture);
    let format = want.inputs.first().cloned().unwrap_or_else(|| panic!("conformance: the speaker offers nothing"));
    let handle = stream
        .open_talk(want, ConsumerTag::new("test"))
        .await
        .unwrap_or_else(|e| panic!("conformance: the line did not open: {e}"));
    let start = tokio::time::Instant::now();
    for frame in frames(&format, 2_000) {
        handle.send(frame).unwrap_or_else(|e| panic!("conformance: a stalled speaker made send fail: {e}"));
    }
    assert!(start.elapsed() < Duration::from_secs(1), "conformance: send never waits for the speaker");
    let stats = handle.stats();
    assert!(
        stats.input.queued_bytes <= 4 * 1024,
        "conformance: the line's queue is bounded, holds {}",
        stats.input.queued_bytes
    );
    fixture.stall(false);
}

async fn a_failing_open_leaves_nothing(fixture: &dyn SpeakerFixture) {
    if !fixture.fail_next_open(TalkError::Busy("scripted".to_owned())) {
        return;
    }
    let (hub, stream) = hub_of(fixture, limits());
    let failed = stream.open_talk(wants(fixture), ConsumerTag::new("test")).await;
    assert!(matches!(failed, Err(TalkError::Busy(_))), "conformance: the open's error comes back, got {failed:?}");
    assert_eq!(hub.talk_lines(), 0, "conformance: a failed open holds no place");
    assert_eq!(fixture.sessions_open(), 0, "conformance: a failed open leaves no session");
    let snapshot = stream.snapshot();
    assert!(snapshot.consumers.is_empty(), "conformance: a failed open leaves no consumer");
    let handle = stream.open_talk(wants(fixture), ConsumerTag::new("test")).await;
    assert!(handle.is_ok(), "conformance: the speaker is usable after a failed open, got {handle:?}");
}

async fn an_open_that_hangs_is_abandoned(fixture: &dyn SpeakerFixture) {
    if !fixture.hang_next_open() {
        return;
    }
    let mut limits = limits();
    limits.talk.open_timeout = Duration::from_millis(300);
    let (hub, stream) = hub_of(fixture, limits);
    let start = tokio::time::Instant::now();
    let failed = timeout(Duration::from_secs(3), stream.open_talk(wants(fixture), ConsumerTag::new("test")))
        .await
        .unwrap_or_else(|_| panic!("conformance: an open that hangs was not abandoned at the open timeout"));
    assert!(matches!(failed, Err(TalkError::TimedOut(_))), "conformance: the hung open times out, got {failed:?}");
    assert!(start.elapsed() < Duration::from_secs(2), "conformance: abandoned within the open timeout");
    assert_eq!(hub.talk_lines(), 0, "conformance: the abandoned open holds no place");
}

async fn a_hanging_up_speaker_ends_the_line(fixture: &dyn SpeakerFixture) {
    let (hub, stream) = hub_of(fixture, limits());
    let handle = stream
        .open_talk(wants(fixture), ConsumerTag::new("test"))
        .await
        .unwrap_or_else(|e| panic!("conformance: the line did not open: {e}"));
    if !fixture.hang_up() {
        return;
    }
    let reason = timeout(Duration::from_secs(2), handle.ended())
        .await
        .unwrap_or_else(|_| panic!("conformance: a speaker that hung up did not end the line"));
    assert!(!matches!(reason, TalkError::TakenOver), "conformance: the reason is the speaker's, got {reason:?}");
    assert!(
        eventually(Duration::from_secs(1), || hub.talk_lines() == 0).await,
        "conformance: the line's place is given back"
    );
}
