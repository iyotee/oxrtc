//! The operator's maintenance slate (F24A4, `POST /api/slate`): a slate shown
//! on a stream whose source is healthy, with its own text and an end. The
//! hub keeps it by stream name ([`ForcedSet`]); a slot's controller reads it
//! with the rest of its facts, so the cause is [`crate::GapCause::Forced`] and
//! the cutover rules are the ones of any slate, in both directions.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use tokio::task::AbortHandle;

use crate::gap::{GapError, MAX_TEXT_BYTES};

/// The longest a maintenance slate may be asked to last.
pub const MAX_FORCE: Duration = Duration::from_secs(24 * 3600);

/// What the operator asks of a maintenance slate.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GapForce {
    /// What it says (at most [`MAX_TEXT_BYTES`] bytes, no control character),
    /// else the stream's `forced` text, else the default.
    pub text: Option<String>,
    /// How long it lasts, from 1 s to [`MAX_FORCE`]; none: until it is lifted.
    pub lasts: Option<Duration>,
}

/// A maintenance slate that is set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForcedGap {
    /// What it says, when the operator gave a text.
    pub text: Option<String>,
    /// When it ends by itself, when it has an end.
    pub until: Option<SystemTime>,
    /// When it was set (kept when the same text is asked again).
    pub since: SystemTime,
}

struct Entry {
    shown: ForcedGap,
    generation: u64,
    /// The timer that lifts it; aborted when it is replaced or lifted first.
    timer: Option<AbortHandle>,
}

impl Drop for Entry {
    fn drop(&mut self) {
        if let Some(timer) = &self.timer {
            timer.abort();
        }
    }
}

/// The maintenance slates of one hub, by stream name.
#[derive(Default)]
pub(crate) struct ForcedSet {
    entries: Mutex<HashMap<String, Entry>>,
    generation: AtomicU64,
}

impl ForcedSet {
    /// What is set for `stream`, if anything.
    pub(crate) fn get(&self, stream: &str) -> Option<ForcedGap> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner).get(stream).map(|entry| entry.shown.clone())
    }

    /// Sets a maintenance slate on `stream` (replacing one), or lifts it
    /// (`None`). `timer` starts what calls [`Self::expire`] with the entry's
    /// generation when its time is up. Whether anything changed.
    pub(crate) fn set(
        &self,
        stream: &str,
        force: Option<GapForce>,
        max_streams: usize,
        timer: impl FnOnce(u64, Duration) -> Result<AbortHandle, GapError>,
    ) -> Result<bool, GapError> {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(force) = force else {
            return Ok(entries.remove(stream).is_some());
        };
        check(&force)?;
        if entries.len() >= max_streams && !entries.contains_key(stream) {
            return Err(GapError::Invalid("too many streams with a maintenance slate"));
        }
        let generation = self.generation.fetch_add(1, Ordering::Relaxed);
        let until = force.lasts.and_then(|lasts| SystemTime::now().checked_add(lasts));
        let timer = force.lasts.map(|lasts| timer(generation, lasts)).transpose()?;
        let old = entries.get(stream).map(|old| &old.shown);
        let changed = old.is_none_or(|old| old.text != force.text);
        let since = old.filter(|_| !changed).map_or_else(SystemTime::now, |old| old.since);
        let shown = ForcedGap { text: force.text, until, since };
        entries.insert(stream.to_owned(), Entry { shown, generation, timer });
        Ok(changed)
    }

    /// Lifts `stream`'s maintenance slate when it is still the one of
    /// `generation` (its time is up). Whether it was lifted.
    pub(crate) fn expire(&self, stream: &str, generation: u64) -> bool {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        if entries.get(stream).is_some_and(|entry| entry.generation == generation) {
            // The timer is the task running this: it ends by itself.
            if let Some(mut entry) = entries.remove(stream) {
                entry.timer = None;
            }
            return true;
        }
        false
    }

    /// Lifts the maintenance slate of a stream that is gone.
    pub(crate) fn forget(&self, stream: &str) -> bool {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner).remove(stream).is_some()
    }
}

fn check(force: &GapForce) -> Result<(), GapError> {
    if let Some(text) = &force.text {
        if text.len() > MAX_TEXT_BYTES {
            return Err(GapError::Invalid("the text is longer than 256 bytes"));
        }
        if text.chars().any(|c| c.is_control() && c != '\n') {
            return Err(GapError::Invalid("the text holds a control character"));
        }
    }
    if let Some(lasts) = force.lasts
        && (lasts < Duration::from_secs(1) || lasts > MAX_FORCE)
    {
        return Err(GapError::Invalid("a maintenance slate lasts from 1 second to 24 hours"));
    }
    Ok(())
}

#[cfg(test)]
#[path = "gap_force_tests.rs"]
mod tests;
