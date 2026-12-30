//! The recordings on disk, as playback, the control routes and retention ask
//! for them: every template's tree walked within the bounds of [`walk()`], a
//! segment's header read once and kept while its file keeps its size and time,
//! at most a few files read at once.
//!
//! Every call reads the disk and blocks: an asynchronous caller makes it from a
//! blocking thread. Nothing here writes.
//!
//! [`walk()`]: crate::walk()

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use jiff::tz::TimeZone;

use crate::cache::Cache;
use crate::codec::SegmentName;
use crate::header::{Header, Probe};
use crate::ledger::{Ledger, Usage};
use crate::spans::{Moment, Span, clamp, concatenate, later};
use crate::template::PathTemplate;
use crate::walk::{WalkLimits, walk_entries};

/// Most headers kept.
pub const INDEX_ENTRIES: usize = 100_000;

/// Most files read at once for one call, and most threads all calls add.
pub const READERS: usize = 8;

/// The bounds of a store.
#[derive(Debug, Clone, Copy)]
pub struct StoreLimits {
    /// Of one walk of a tree.
    pub walk: WalkLimits,
    /// Most headers kept.
    pub index: usize,
    /// Most files read at once.
    pub readers: usize,
}

impl Default for StoreLimits {
    fn default() -> Self {
        Self { walk: WalkLimits::default(), index: INDEX_ENTRIES, readers: READERS }
    }
}

/// One file of a stream's recordings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    /// Where it is.
    pub path: PathBuf,
    /// The instant of its first sample, from its name.
    pub start: Moment,
    /// Its size.
    pub bytes: u64,
    /// When it was last written.
    pub modified: SystemTime,
    /// What it says of itself, `None` when it cannot be read or holds no
    /// media.
    pub header: Option<Header>,
}

/// What is kept of one stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamUsage {
    /// The stream.
    pub name: String,
    /// Its files and their bytes.
    pub usage: Usage,
    /// The first instant recorded.
    pub first: Moment,
    /// The end of its newest readable file.
    pub last: Moment,
    /// Whether a file of it is being written now.
    pub recording: bool,
}

/// What a store has done.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct StoreStats {
    /// Files read for their header.
    pub reads: u64,
    /// Walks that stopped at their most entries: the tree holds more.
    pub truncated_walks: u64,
}

struct File {
    path: PathBuf,
    stream: String,
    start: Moment,
    bytes: u64,
    modified: SystemTime,
}

impl File {
    /// Asks the file itself: a directory's listing may be behind a file that
    /// is being written (Windows).
    fn refresh(&mut self) {
        if let Ok(found) = std::fs::symlink_metadata(&self.path) {
            self.bytes = found.len();
            self.modified = found.modified().unwrap_or(UNIX_EPOCH);
        }
    }

    fn segment(self, header: Option<Header>) -> Segment {
        Segment { path: self.path, start: self.start, bytes: self.bytes, modified: self.modified, header }
    }
}

struct State {
    cache: Cache,
    ledger: Ledger,
    /// The files being written.
    open: HashSet<PathBuf>,
    /// Reading threads that may still be added.
    helpers: usize,
}

/// The recordings under some path templates.
pub struct Store {
    templates: Vec<PathTemplate>,
    zone: TimeZone,
    probe: Arc<dyn Probe>,
    limits: StoreLimits,
    state: Mutex<State>,
    reads: AtomicU64,
    truncated: AtomicU64,
}

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Store").field("templates", &self.templates).finish_non_exhaustive()
    }
}

impl Store {
    /// The store of `templates` (the recorder's, and each stream's own). `zone`
    /// reads the names that hold neither `%z` nor `%s`.
    pub fn new(templates: Vec<PathTemplate>, zone: TimeZone, probe: Arc<dyn Probe>, limits: StoreLimits) -> Self {
        let state = State {
            cache: Cache::new(limits.index),
            ledger: Ledger::default(),
            open: HashSet::new(),
            helpers: limits.readers.saturating_sub(1),
        };
        Self {
            templates,
            zone,
            probe,
            limits,
            state: Mutex::new(state),
            reads: AtomicU64::new(0),
            truncated: AtomicU64::new(0),
        }
    }

    /// Every file of `stream`, oldest first, with what each says.
    pub fn segments(&self, stream: &str) -> Vec<Segment> {
        let files = self.files(Some(stream));
        let headers = self.headers(&files);
        files.into_iter().zip(headers).map(|(file, header)| file.segment(header)).collect()
    }

    /// The readable segments of `stream` that a request from `start` to `end`
    /// looks at, as MediaMTX picks them: from the last one that starts by
    /// `start`, those that start by `end`. No other file is read, but those
    /// before `start` that turn out to say nothing.
    pub fn find(&self, stream: &str, start: Option<SystemTime>, end: Option<SystemTime>) -> Vec<Segment> {
        let mut files = self.files(Some(stream));
        if let Some(end) = end {
            files.retain(|file| file.start.time <= end);
        }
        if let Some(start) = start {
            let by_then = files.partition_point(|file| file.start.time <= start);
            // A file that says nothing cannot stand for the one before it.
            let readable = |file: &File| self.headers(std::slice::from_ref(file)).iter().any(Option::is_some);
            let from = files.iter().take(by_then).rposition(readable).unwrap_or(0);
            files.drain(..from);
        }
        let headers = self.headers(&files);
        let found = files.into_iter().zip(headers).filter(|(_, header)| header.is_some());
        found.map(|(file, header)| file.segment(header)).collect()
    }

    /// The spans of `stream` from `start` to `end`: what `list` answers. Empty
    /// when nothing is recorded there.
    pub fn list(&self, stream: &str, start: Option<Moment>, end: Option<SystemTime>) -> Vec<Span> {
        if start.zip(end).is_some_and(|(start, end)| start.time > end) {
            return Vec::new();
        }
        let found = self.find(stream, start.map(|start| start.time), end);
        let mut spans = concatenate(found.iter().filter_map(|s| s.header.as_ref().map(|header| (s.start, header))));
        clamp(&mut spans, start, end);
        spans
    }

    /// Every stream that has recordings, by name. Of each stream's files only
    /// the newest is read, for its end.
    pub fn streams(&self) -> Vec<StreamUsage> {
        let mut streams: BTreeMap<String, Vec<File>> = BTreeMap::new();
        for file in self.files(None) {
            streams.entry(file.stream.clone()).or_default().push(file);
        }
        let mut out = Vec::with_capacity(streams.len());
        for (name, files) in streams {
            let (Some(first), Some(newest)) = (files.first().map(|f| f.start), files.last().map(|f| f.start)) else {
                continue;
            };
            let end = |file: &File| {
                let header = self.headers(std::slice::from_ref(file)).into_iter().next().flatten()?;
                Some(Moment { time: later(file.start.time, header.duration), ..file.start })
            };
            let last = files.iter().rev().find_map(end).unwrap_or(newest);
            let state = self.state();
            let recording = files.iter().any(|file| state.open.contains(&file.path));
            let usage = state.ledger.of(&name);
            drop(state);
            out.push(StreamUsage { name, usage, first, last, recording });
        }
        out
    }

    /// A file of the recorder's now exists and is being written.
    pub fn opened(&self, path: &Path) {
        let Some(name) = self.name_of(path) else { return };
        let bytes = std::fs::symlink_metadata(path).map_or(0, |found| found.len());
        let mut state = self.state();
        state.open.insert(path.to_path_buf());
        state.ledger.set(&name.stream, path.to_path_buf(), bytes);
    }

    /// A file of the recorder's is complete: it is read now, once, so that no
    /// request has to.
    pub fn closed(&self, path: &Path) {
        let Some(name) = self.name_of(path) else { return };
        {
            let mut state = self.state();
            state.open.remove(path);
            // The duration is written into the header without moving the time
            // of the file: what was read while it grew is not to be trusted.
            state.cache.remove(path);
        }
        let mut file = self.file(path.to_path_buf(), name, 0, UNIX_EPOCH);
        file.refresh();
        self.state().ledger.set(&file.stream, file.path.clone(), file.bytes);
        self.headers(std::slice::from_ref(&file));
    }

    /// A file is no more.
    pub fn removed(&self, path: &Path) {
        let name = self.name_of(path);
        let mut state = self.state();
        state.open.remove(path);
        state.cache.remove(path);
        if let Some(name) = name {
            state.ledger.remove(&name.stream, path);
        }
    }

    /// What every recording weighs, as far as the calls made so far have seen
    /// the trees (all of them after [`Self::warm_up`] or [`Self::streams`]).
    pub fn usage(&self) -> Usage {
        self.state().ledger.total()
    }

    /// What `stream`'s recordings weigh.
    pub fn usage_of(&self, stream: &str) -> Usage {
        self.state().ledger.of(stream)
    }

    /// What the store has done so far.
    pub fn stats(&self) -> StoreStats {
        StoreStats {
            reads: self.reads.load(Ordering::Relaxed),
            truncated_walks: self.truncated.load(Ordering::Relaxed),
        }
    }

    /// Reads the headers ahead of the first request, newest first, at most
    /// `per_second` of them a second (0: as fast as they come), until `stop`.
    /// Returns how many files it looked at.
    pub fn warm_up(&self, per_second: u32, stop: &AtomicBool) -> usize {
        let mut files = self.files(None);
        files.sort_by_key(|file| std::cmp::Reverse(file.start.time));
        files.truncate(self.limits.index);
        let pause = Duration::from_secs(1).checked_div(per_second).unwrap_or_default();
        let mut looked = 0;
        for file in &files {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            let before = self.reads.load(Ordering::Relaxed);
            self.headers(std::slice::from_ref(file));
            looked += 1;
            if self.reads.load(Ordering::Relaxed) != before && !pause.is_zero() {
                std::thread::sleep(pause);
            }
        }
        looked
    }

    fn state(&self) -> MutexGuard<'_, State> {
        // Nothing is left half done under the lock.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn name_of(&self, path: &Path) -> Option<SegmentName> {
        self.templates.iter().find_map(|template| template.decode(path, &self.zone))
    }

    fn file(&self, path: PathBuf, name: SegmentName, bytes: u64, modified: SystemTime) -> File {
        let start = Moment { time: name.start, offset_s: name.offset_s };
        File { path, stream: name.stream, start, bytes, modified }
    }

    /// The files of `stream`, or of every stream, oldest first.
    fn files(&self, stream: Option<&str>) -> Vec<File> {
        let mut files = Vec::new();
        let mut seen = HashSet::new();
        for template in &self.templates {
            let dirs = match stream.map(|stream| template.stream_dirs(stream)) {
                None => Vec::new(),
                Some(Ok(dirs)) => dirs,
                // No file of this template can be that stream's.
                Some(Err(_)) => continue,
            };
            let stats = walk_entries(template.root(), &dirs, self.limits.walk, &mut |entry| {
                let path = entry.path();
                let Some(name) = template.decode(&path, &self.zone) else { return };
                if stream.is_some_and(|stream| stream != name.stream) {
                    return;
                }
                let Ok(found) = entry.metadata() else { return };
                // Two templates may name one tree.
                if self.templates.len() > 1 && !seen.insert(path.clone()) {
                    return;
                }
                let modified = found.modified().unwrap_or(UNIX_EPOCH);
                files.push(self.file(path, name, found.len(), modified));
            });
            if stats.full {
                self.truncated.fetch_add(1, Ordering::Relaxed);
            }
        }
        files.sort_by(|a, b| (a.start.time, &a.path).cmp(&(b.start.time, &b.path)));

        // Only the newest file of a stream, and those the recorder says are
        // open, can be growing.
        let mut newest = HashSet::new();
        let open = self.state().open.clone();
        for file in files.iter_mut().rev() {
            if newest.insert(file.stream.clone()) || open.contains(&file.path) {
                file.refresh();
            }
        }

        let mut state = self.state();
        state.ledger.forget(stream);
        for file in &files {
            state.ledger.set(&file.stream, file.path.clone(), file.bytes);
        }
        drop(state);
        files
    }
}

#[path = "store_read.rs"]
mod read;

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
