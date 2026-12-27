//! Capture lifecycle: one at a time, process-wide, with per-thread
//! recording so a hot path never takes a lock another thread contends for.
//!
//! Each thread that records a span while a capture runs owns one table,
//! reached only by that thread until the capture stops: the `Mutex` around
//! it is never contended (no other thread ever touches it), so recording
//! costs no cross-thread lock, only the cost of an uncontended lock
//! acquisition. A true lock-free design would need `unsafe`, which this
//! workspace forbids.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use tracing::callsite::rebuild_interest_cache;

use crate::table::SpanTable;

static CAPTURING: AtomicBool = AtomicBool::new(false);
/// Whether any capture, of spans or of the native sampler, holds the one
/// slot: `CAPTURING` alone is only the span profiler's flag, and a native
/// capture must not turn the span call sites on.
static BUSY: AtomicBool = AtomicBool::new(false);

/// The one capture slot, held while a capture runs and released when it is
/// dropped.
#[derive(Debug)]
pub(crate) struct Slot(());

impl Slot {
    /// Takes the slot, or [`Busy`] when a capture holds it.
    pub(crate) fn take() -> Result<Self, Busy> {
        BUSY.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).map(|_| Self(())).map_err(|_| Busy)
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::Release);
    }
}

fn registry() -> &'static Mutex<Vec<Arc<Mutex<SpanTable>>>> {
    static REGISTRY: OnceLock<Mutex<Vec<Arc<Mutex<SpanTable>>>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(Vec::new()))
}

thread_local! {
    static THIS_THREAD: Arc<Mutex<SpanTable>> = Arc::new(Mutex::new(SpanTable::default()));
    static REGISTERED: Cell<bool> = const { Cell::new(false) };
}

/// Whether a capture is running: read by the profiler's filter on every
/// span that a call site cached no answer for.
pub fn is_capturing() -> bool {
    CAPTURING.load(Ordering::Relaxed)
}

/// Adds one closed span's cost to this thread's table, registering it on
/// first use.
pub(crate) fn record(path: &[&'static str], busy_nanos: u64) {
    // A span that opened during a capture and closes after it ended must not
    // leak into the next one.
    if !is_capturing() {
        return;
    }
    THIS_THREAD.with(|table| {
        if !REGISTERED.with(Cell::get) {
            registry().lock().unwrap_or_else(PoisonError::into_inner).push(table.clone());
            REGISTERED.with(|r| r.set(true));
        }
        table.lock().unwrap_or_else(PoisonError::into_inner).record(path, busy_nanos);
    });
}

/// A capture already running: [`start`] refuses a second one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("a capture is already running")]
pub struct Busy;

/// A running capture; [`CaptureGuard::stop`] ends it and returns the merged
/// table.
#[derive(Debug)]
pub struct CaptureGuard {
    started: Instant,
    ended: bool,
    _slot: Slot,
}

impl CaptureGuard {
    /// Stops the capture and merges every thread's table into one, bounded
    /// as [`SpanTable::record`] bounds it. A capture dropped without
    /// calling this also stops it (see [`Drop`]), discarding the numbers:
    /// callers that want them call this.
    pub fn stop(mut self) -> (SpanTable, Duration) {
        let elapsed = self.started.elapsed();
        self.end();
        let mut merged = SpanTable::default();
        let mut tables = registry().lock().unwrap_or_else(PoisonError::into_inner);
        for table in tables.iter() {
            let taken = std::mem::take(&mut *table.lock().unwrap_or_else(PoisonError::into_inner));
            merged.merge(taken);
        }
        // A thread that ended leaves only the registry holding its table.
        tables.retain(|table| Arc::strong_count(table) > 1);
        (merged, elapsed)
    }

    fn end(&mut self) {
        if !self.ended {
            self.ended = true;
            CAPTURING.store(false, Ordering::Release);
            // The call sites cached "interested" while the capture ran.
            rebuild_interest_cache();
        }
    }
}

impl Drop for CaptureGuard {
    fn drop(&mut self) {
        self.end();
    }
}

/// Starts a capture, refusing a second one while the first still runs
/// ([`Busy`]). Clears every thread's table first, so [`CaptureGuard::stop`]
/// reports only what happened between the two.
pub fn start() -> Result<CaptureGuard, Busy> {
    let slot = Slot::take()?;
    CAPTURING.store(true, Ordering::Release);
    for table in registry().lock().unwrap_or_else(PoisonError::into_inner).iter() {
        *table.lock().unwrap_or_else(PoisonError::into_inner) = SpanTable::default();
    }
    // The profiling call sites answered "never" (and `tracing` cached it)
    // while no capture ran: ask every one again now that the flag is up.
    rebuild_interest_cache();
    Ok(CaptureGuard { started: Instant::now(), ended: false, _slot: slot })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use crate::test_lock::ONLY_ONE_CAPTURE_TEST_AT_A_TIME;

    #[test]
    fn a_capture_started_twice_answers_busy_then_stops_and_restarts() {
        let _exclusive = ONLY_ONE_CAPTURE_TEST_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
        let guard = start().expect("the first capture starts");
        assert_eq!(start().unwrap_err(), Busy);
        let (_table, _elapsed) = guard.stop();
        assert!(!is_capturing(), "stop() ends the capture");
        start().expect("a new capture starts once the first stopped").stop();
    }

    #[test]
    fn record_without_a_running_capture_is_harmless() {
        // No capture lock taken: recording when nothing reads it must never
        // panic, race, or grow without bound, whatever else runs meanwhile.
        record(&["isolated_test_path"], 1);
    }
}
