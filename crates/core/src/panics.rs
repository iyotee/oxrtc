//! The panic counter (F21D4).
//!
//! The workspace denies a panic on input, so a panic in a running server is a
//! bug. [`install`] puts a hook in front of the one already there: it counts
//! the panic, remembers WHERE it happened (the source location, never the
//! message, which may carry what a client sent) and lets the previous hook run,
//! so the default report and the log line are what they were. The count is
//! `oxrtc_panics_total` on the metrics page and a line of `GET /api/stack`; a
//! non-zero value is a bug report.

use std::panic::PanicHookInfo;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

static COUNT: AtomicU64 = AtomicU64::new(0);
static LAST: Mutex<Option<String>> = Mutex::new(None);
static INSTALLED: OnceLock<()> = OnceLock::new();

/// Panics since the hook was installed.
pub fn count() -> u64 {
    COUNT.load(Ordering::Relaxed)
}

/// Where the last panic happened (`file:line:column`), when there was one.
pub fn last_location() -> Option<String> {
    LAST.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

fn record(info: &PanicHookInfo<'_>) {
    COUNT.fetch_add(1, Ordering::Relaxed);
    if let Some(at) = info.location() {
        let place: String = format!("{}:{}:{}", at.file(), at.line(), at.column())
            .chars()
            .filter(|c| !c.is_control())
            .take(200)
            .collect();
        *LAST.lock().unwrap_or_else(PoisonError::into_inner) = Some(place);
    }
}

/// Counts the panics of this process from now on. Once only: a second call
/// does nothing. The hook that was there runs after the count.
pub fn install() {
    if INSTALLED.set(()).is_err() {
        return;
    }
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        record(info);
        previous(info);
    }));
}
