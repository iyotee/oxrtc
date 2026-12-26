//! What the recorders say of themselves: one [`Status`] a stream, and the
//! [`Stats`] of them all.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use crate::sink::EndReason;

/// What a stream's recorder is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Asking the stream for its tracks.
    Starting,
    /// A segment is open.
    Recording,
    /// Subscribed or retrying, with no media to write: the source is down,
    /// silent, or has not sent a keyframe yet; or the stream does not exist.
    Waiting,
    /// The stream has no track that can be written.
    Unsupported,
    /// The last attempt failed; it is retried after a pause.
    Error,
    /// `record.max_streams` recorders run already.
    Refused,
    /// Stopped: the stream was removed or is no longer selected.
    Stopped,
}

impl State {
    /// Its name in the API and the log.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Recording => "recording",
            Self::Waiting => "waiting",
            Self::Unsupported => "unsupported",
            Self::Error => "error",
            Self::Refused => "refused",
            Self::Stopped => "stopped",
        }
    }
}

/// The last segment closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SegmentSummary {
    /// Its number in its run.
    pub number: u64,
    /// The wall time of its first sample.
    pub wall: SystemTime,
    /// How long it lasts.
    pub duration: Duration,
    /// Its bytes, the init segment included.
    pub bytes: u64,
    /// Why it was closed.
    pub reason: EndReason,
}

/// One stream's recorder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    /// The stream.
    pub stream: String,
    /// What it is doing.
    pub state: State,
    /// Since when it has been doing it.
    pub since: SystemTime,
    /// Segments closed.
    pub segments: u64,
    /// Parts written.
    pub parts: u64,
    /// Bytes written, init segments included.
    pub bytes: u64,
    /// Times frames were lost because the recorder fell behind its queue.
    pub holes: u64,
    /// Times it subscribed again after a subscription ended or failed.
    pub restarts: u64,
    /// Times the sink failed.
    pub errors: u64,
    /// The codecs of the stream that are not written.
    pub skipped: Vec<&'static str>,
    /// The last segment closed.
    pub last_segment: Option<SegmentSummary>,
    /// Why the last attempt ended or failed. It holds no source address.
    pub last_error: Option<String>,
}

impl Status {
    pub(crate) fn new(stream: &str, state: State) -> Self {
        Self {
            stream: stream.to_owned(),
            state,
            since: SystemTime::now(),
            segments: 0,
            parts: 0,
            bytes: 0,
            holes: 0,
            restarts: 0,
            errors: 0,
            skipped: Vec::new(),
            last_segment: None,
            last_error: None,
        }
    }
}

/// The counters of every recorder since the server started, and how many
/// there are now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Stats {
    /// Recorders running.
    pub recorders: usize,
    /// Of them, those with a segment open.
    pub recording: usize,
    /// Streams refused by `record.max_streams`.
    pub refused: usize,
    /// Segments closed.
    pub segments: u64,
    /// Parts written.
    pub parts: u64,
    /// Bytes written.
    pub bytes: u64,
    /// Holes.
    pub holes: u64,
    /// Restarts.
    pub restarts: u64,
    /// Sink failures.
    pub errors: u64,
}

/// The counters that outlive the recorders.
#[derive(Debug, Default)]
pub(crate) struct Totals {
    segments: AtomicU64,
    parts: AtomicU64,
    bytes: AtomicU64,
    holes: AtomicU64,
    restarts: AtomicU64,
    errors: AtomicU64,
}

impl Totals {
    pub(crate) fn stats(&self) -> Stats {
        let read = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
        Stats {
            segments: read(&self.segments),
            parts: read(&self.parts),
            bytes: read(&self.bytes),
            holes: read(&self.holes),
            restarts: read(&self.restarts),
            errors: read(&self.errors),
            ..Stats::default()
        }
    }
}

/// A recorder's own status, and the totals it adds to.
#[derive(Debug, Clone)]
pub(crate) struct Board {
    status: Arc<Mutex<Status>>,
    totals: Arc<Totals>,
}

impl Board {
    pub(crate) fn new(stream: &str, totals: Arc<Totals>) -> Self {
        Self { status: Arc::new(Mutex::new(Status::new(stream, State::Starting))), totals }
    }

    pub(crate) fn read(&self) -> Status {
        self.lock().clone()
    }

    pub(crate) fn state(&self, state: State) {
        let mut status = self.lock();
        if status.state != state {
            status.state = state;
            status.since = SystemTime::now();
        }
    }

    pub(crate) fn error(&self, error: String) {
        self.lock().last_error = Some(error);
    }

    pub(crate) fn skipped(&self, skipped: &[&'static str]) {
        skipped.clone_into(&mut self.lock().skipped);
    }

    pub(crate) fn opened(&self, bytes: usize) {
        self.lock().bytes += bytes as u64;
        self.totals.bytes.fetch_add(bytes as u64, Ordering::Relaxed);
    }

    pub(crate) fn part(&self, bytes: usize) {
        let mut status = self.lock();
        status.parts += 1;
        status.bytes += bytes as u64;
        self.totals.parts.fetch_add(1, Ordering::Relaxed);
        self.totals.bytes.fetch_add(bytes as u64, Ordering::Relaxed);
    }

    pub(crate) fn closed(&self, summary: SegmentSummary) {
        let mut status = self.lock();
        status.segments += 1;
        status.last_segment = Some(summary);
        self.totals.segments.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn hole(&self) {
        self.lock().holes += 1;
        self.totals.holes.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn restart(&self) {
        self.lock().restarts += 1;
        self.totals.restarts.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn sink_failed(&self, error: String) {
        let mut status = self.lock();
        status.errors += 1;
        status.last_error = Some(error);
        self.totals.errors.fetch_add(1, Ordering::Relaxed);
    }

    fn lock(&self) -> MutexGuard<'_, Status> {
        self.status.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
