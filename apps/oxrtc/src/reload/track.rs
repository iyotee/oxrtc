//! The watcher's decision, with no clock and no file system of its own:
//! [`Tracker::observe`] is given the time and the stamps of the files, and
//! says whether a reload is due. That is what the properties in
//! `watch_tests.rs` hold to: never a reload on a stamp that did not move, at
//! most one per interval, and always one after a change that stays.

use std::path::PathBuf;
use std::time::{Duration, SystemTime};

/// The longest a file is waited for while it keeps changing (a writer that
/// writes a byte every 10 ms): then it is read once as it is.
pub const MAX_WAIT: Duration = Duration::from_secs(10);

/// What the file system says about one file; two equal values are the same
/// file with the same content as far as a stamp can tell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seen {
    /// Its length in bytes.
    pub len: u64,
    /// Its modification time.
    pub modified: Option<SystemTime>,
    /// Which file it is: the device and inode on Unix, the creation time on
    /// Windows (an editor that writes a new file and renames it over the old
    /// one changes this, whatever it does to the other two).
    pub identity: Option<(u64, u64)>,
    /// Where the path leads (a symlink swapped for another one).
    pub real: Option<PathBuf>,
}

/// `None`: the file is not there.
pub type Stamp = Option<Seen>;

/// A path and what was seen of it.
pub type Entry = (PathBuf, Stamp);

/// What one look at the files decides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Nothing moved since the last load.
    Idle,
    /// Something moved and has not stayed as it is long enough.
    Waiting,
    /// It stayed (or was waited out): read the files and load them.
    Reload,
}

/// The state behind the verdicts.
#[derive(Debug, Default)]
pub struct Tracker {
    /// The stamps the running configuration was loaded from.
    loaded: Vec<Entry>,
    /// The stamps at the last look.
    seen: Vec<Entry>,
    /// When the first stamp of the change being waited for moved.
    pending: Option<Duration>,
    /// When a stamp last moved.
    moved: Duration,
    /// When a reload was last started.
    last_reload: Option<Duration>,
}

/// `stamps`, with every vanished file taken for what it was when it was
/// loaded: a file that is gone is not a change (an editor deletes the file
/// and writes it again; a deployment tool swaps a directory).
fn kept(stamps: &[Entry], loaded: &[Entry]) -> Vec<Entry> {
    stamps
        .iter()
        .map(|(path, stamp)| match stamp {
            Some(_) => (path.clone(), stamp.clone()),
            None => {
                let before = loaded.iter().find(|(p, _)| p == path).and_then(|(_, s)| s.clone());
                (path.clone(), before)
            }
        })
        .collect()
}

impl Tracker {
    /// A tracker for a server that loaded `loaded`.
    pub fn new(loaded: Vec<Entry>) -> Self {
        Self { seen: loaded.clone(), loaded, ..Self::default() }
    }

    /// The paths that were there when the files were loaded and are not now.
    pub fn gone(&self, stamps: &[Entry]) -> Vec<PathBuf> {
        stamps
            .iter()
            .filter(|(path, stamp)| stamp.is_none() && self.loaded.iter().any(|(p, s)| p == path && s.is_some()))
            .map(|(path, _)| path.clone())
            .collect()
    }

    /// One look at the files at `now` (time since the watcher began).
    /// `settle`: how long a changed file must stay as it is; `interval`: the
    /// least time between two reloads.
    pub fn observe(&mut self, now: Duration, stamps: &[Entry], settle: Duration, interval: Duration) -> Verdict {
        let stamps = kept(stamps, &self.loaded);
        if stamps == self.loaded {
            self.seen = stamps;
            self.pending = None;
            return Verdict::Idle;
        }
        let moving = stamps != self.seen;
        if moving {
            self.seen = stamps;
            self.moved = now;
            self.pending.get_or_insert(now);
        }
        // A file that never stops changing is read once at the bound, as it
        // is, rather than never.
        let stable = !moving && now.saturating_sub(self.moved) >= settle;
        let waited_out = self.pending.is_some_and(|since| now.saturating_sub(since) >= MAX_WAIT);
        if !(stable || waited_out) {
            return Verdict::Waiting;
        }
        if self.last_reload.is_some_and(|last| now.saturating_sub(last) < interval) {
            return Verdict::Waiting;
        }
        Verdict::Reload
    }

    /// The files were read and the configuration loaded (or found unchanged)
    /// from `stamps`, taken before they were read. `reloaded`: a reload ran,
    /// which the interval counts.
    pub fn loaded(&mut self, now: Duration, stamps: Vec<Entry>, reloaded: bool) {
        self.seen = stamps.clone();
        self.loaded = stamps;
        self.pending = None;
        if reloaded {
            self.last_reload = Some(now);
        }
    }
}
