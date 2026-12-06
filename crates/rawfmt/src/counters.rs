//! What a pump counts, for `GET /api/streams`.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::format::Format;

/// Counters of one source, shared between the pump that writes them and
/// whoever reports them.
#[derive(Debug, Default)]
pub struct PumpCounters {
    bytes: AtomicU64,
    frames: AtomicU64,
    resyncs: AtomicU64,
    errors: AtomicU64,
    skipped: AtomicU64,
    clock_jumps: AtomicU64,
    peak_held: AtomicU64,
    format: Mutex<Option<Format>>,
}

/// A reading of [`PumpCounters`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PumpStats {
    /// Bytes read from the stream.
    pub bytes: u64,
    /// Frames the sink took.
    pub frames: u64,
    /// Times a reader lost sync and found it again.
    pub resyncs: u64,
    /// Units dropped: frames the sink refused, units a reader gave up on.
    pub errors: u64,
    /// Bytes a reader threw away to find sync again, and junk before a format.
    pub skipped_bytes: u64,
    /// Times the stream's clock jumped and the pump placed it again.
    pub clock_jumps: u64,
    /// The most bytes a reader held between two reads.
    pub peak_held: u64,
    /// The format the stream was, once known.
    pub format: Option<Format>,
}

impl PumpCounters {
    pub(crate) fn add_bytes(&self, n: usize) {
        self.bytes.fetch_add(n as u64, Ordering::Relaxed);
    }

    pub(crate) fn add_frame(&self) {
        self.frames.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn add_resync(&self, skipped: usize) {
        self.resyncs.fetch_add(1, Ordering::Relaxed);
        self.add_skipped(skipped);
    }

    pub(crate) fn add_skipped(&self, n: usize) {
        self.skipped.fetch_add(n as u64, Ordering::Relaxed);
    }

    pub(crate) fn add_error(&self) {
        self.errors.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn add_clock_jump(&self) {
        self.clock_jumps.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn held(&self, n: usize) {
        self.peak_held.fetch_max(n as u64, Ordering::Relaxed);
    }

    pub(crate) fn set_format(&self, format: Format) {
        if let Ok(mut slot) = self.format.lock() {
            *slot = Some(format);
        }
    }

    /// The counters now.
    pub fn stats(&self) -> PumpStats {
        PumpStats {
            bytes: self.bytes.load(Ordering::Relaxed),
            frames: self.frames.load(Ordering::Relaxed),
            resyncs: self.resyncs.load(Ordering::Relaxed),
            errors: self.errors.load(Ordering::Relaxed),
            skipped_bytes: self.skipped.load(Ordering::Relaxed),
            clock_jumps: self.clock_jumps.load(Ordering::Relaxed),
            peak_held: self.peak_held.load(Ordering::Relaxed),
            format: self.format.lock().ok().and_then(|slot| *slot),
        }
    }
}
