//! `PathTable::diff`: what a new table asks of the streams (plan 3.6,
//! decision DF), a pure function of two tables.
//!
//! MediaMTX closes a path, and every reader on it, for anything but a few
//! `record*`, `forward` and `rpiCamera*` fields (`pathConfCanBeUpdated`,
//! measured: `maxReaders: 5 -> 6` killed a live reader). oxrtc recreates a
//! stream only when its SOURCES change: what the source is made from (the
//! templates, the fingerprint, the timestamp mode, the capture rules, the
//! keys of a source family) or who may publish to it. Everything else
//! (readers, on-demand delays, `overridePublisher`, redirect, record,
//! forward, hooks, always available, the legacy credentials) is applied to
//! the running stream with no consumer touched.

use std::collections::BTreeMap;

use super::conf::{PathConf, SourceKind};
use super::family::Slot;
use super::table::PathTable;

/// What one entry, or the defaults, asks of the streams it covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Change {
    /// The settings are the same.
    Unchanged,
    /// Applied to the running streams in place.
    Hot,
    /// The streams are made again.
    Recreate,
}

/// What happened to one key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryChange {
    /// New in the table: a stream may now match it.
    Added,
    /// The same settings.
    Unchanged,
    /// Settings applied in place.
    HotUpdate,
    /// The sources changed: the streams it serves are made again.
    Recreate,
    /// Gone: its dynamic streams close, a static stream keeps running with
    /// the defaults.
    Removed,
}

/// What a new table asks, entry by entry, in the order of the keys' text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReloadPlan {
    /// Each key of either table.
    pub entries: Vec<(String, EntryChange)>,
    /// The defaults' own change: it decides the streams no entry covers.
    pub defaults: Change,
}

impl ReloadPlan {
    /// Whether nothing at all changes.
    pub fn is_noop(&self) -> bool {
        self.defaults == Change::Unchanged && self.entries.iter().all(|(_, change)| *change == EntryChange::Unchanged)
    }

    /// Whether a running stream must be looked up again: a key added or
    /// removed can change which entry a name finds (a new pattern sorts
    /// before an old one), an entry that only changed cannot.
    pub fn needs_rematch(&self) -> bool {
        self.entries.iter().any(|(_, change)| matches!(change, EntryChange::Added | EntryChange::Removed))
    }

    /// The change of one key.
    pub fn change_of(&self, key: &str) -> Option<EntryChange> {
        self.entries.iter().find(|(text, _)| text == key).map(|(_, change)| *change)
    }

    /// How many keys are of this change.
    pub fn count(&self, wanted: EntryChange) -> usize {
        self.entries.iter().filter(|(_, change)| *change == wanted).count()
    }
}

/// Whether the stream a source was made for must be made again to follow `new`.
fn source_recreates(old: &SourceKind, new: &SourceKind) -> bool {
    match (old, new) {
        (SourceKind::Sources(a), SourceKind::Sources(b)) => a != b,
        (SourceKind::Sources(_), _) | (_, SourceKind::Sources(_)) => true,
        // A publisher or a redirect target is read on each request.
        _ => false,
    }
}

/// How the settings `new` differ from `old`.
pub fn classify(old: &PathConf, new: &PathConf) -> Change {
    if old == new {
        return Change::Unchanged;
    }
    let before: BTreeMap<&str, &Slot> = old.slots().collect();
    let after: BTreeMap<&str, &Slot> = new.slots().collect();
    let slots_recreate = before.keys().chain(after.keys()).any(|key| match (before.get(key), after.get(key)) {
        (Some(a), Some(b)) => a != b && (a.family.recreates() || b.family.recreates()),
        (Some(slot), None) | (None, Some(slot)) => slot.family.recreates(),
        (None, None) => false,
    });
    let recreate = source_recreates(&old.source, &new.source)
        || old.use_absolute_timestamp != new.use_absolute_timestamp
        || old.source_fingerprint != new.source_fingerprint
        || old.allow_capture_in_host != new.allow_capture_in_host
        || old.capture_hosts != new.capture_hosts
        || slots_recreate;
    if recreate { Change::Recreate } else { Change::Hot }
}

impl PathTable {
    /// What `new` asks of the streams `old` serves. O(entries).
    pub fn diff(old: &Self, new: &Self) -> ReloadPlan {
        let mut entries = Vec::with_capacity(old.len().max(new.len()));
        let mut before = old.entries().peekable();
        let mut after = new.entries().peekable();
        loop {
            let step = match (before.peek(), after.peek()) {
                (None, None) => break,
                (Some(a), None) => (a.text().to_owned(), EntryChange::Removed, true, false),
                (None, Some(b)) => (b.text().to_owned(), EntryChange::Added, false, true),
                (Some(a), Some(b)) => match a.text().cmp(b.text()) {
                    std::cmp::Ordering::Less => (a.text().to_owned(), EntryChange::Removed, true, false),
                    std::cmp::Ordering::Greater => (b.text().to_owned(), EntryChange::Added, false, true),
                    std::cmp::Ordering::Equal => {
                        let change = match classify(a.conf(), b.conf()) {
                            Change::Unchanged => EntryChange::Unchanged,
                            Change::Hot => EntryChange::HotUpdate,
                            Change::Recreate => EntryChange::Recreate,
                        };
                        (a.text().to_owned(), change, true, true)
                    }
                },
            };
            if step.2 {
                before.next();
            }
            if step.3 {
                after.next();
            }
            entries.push((step.0, step.1));
        }
        ReloadPlan { entries, defaults: classify(old.defaults(), new.defaults()) }
    }
}

#[cfg(test)]
#[path = "diff_tests.rs"]
mod tests;
