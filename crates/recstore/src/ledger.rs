//! What the recordings weigh, per stream and in all, kept as segments are
//! written, removed and looked up: what retention by size reads without
//! walking the tree.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// What some recordings weigh.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Usage {
    /// Their bytes on disk.
    pub bytes: u64,
    /// How many files.
    pub segments: usize,
}

#[derive(Default)]
struct Stream {
    files: HashMap<PathBuf, u64>,
    bytes: u64,
}

impl Stream {
    fn usage(&self) -> Usage {
        Usage { bytes: self.bytes, segments: self.files.len() }
    }

    fn set(&mut self, path: PathBuf, bytes: u64) {
        let before = self.files.insert(path, bytes).unwrap_or(0);
        self.bytes = self.bytes.saturating_sub(before).saturating_add(bytes);
    }
}

#[derive(Default)]
pub(crate) struct Ledger {
    streams: HashMap<String, Stream>,
}

impl Ledger {
    pub(crate) fn set(&mut self, stream: &str, path: PathBuf, bytes: u64) {
        match self.streams.get_mut(stream) {
            Some(held) => held.set(path, bytes),
            None => self.streams.entry(stream.to_owned()).or_default().set(path, bytes),
        }
    }

    pub(crate) fn remove(&mut self, stream: &str, path: &Path) {
        let Some(held) = self.streams.get_mut(stream) else { return };
        if let Some(bytes) = held.files.remove(path) {
            held.bytes = held.bytes.saturating_sub(bytes);
        }
        if held.files.is_empty() {
            self.streams.remove(stream);
        }
    }

    /// Forgets `stream`, or every stream: a walk is about to say what is there.
    pub(crate) fn forget(&mut self, stream: Option<&str>) {
        match stream {
            Some(stream) => drop(self.streams.remove(stream)),
            None => self.streams.clear(),
        }
    }

    pub(crate) fn of(&self, stream: &str) -> Usage {
        self.streams.get(stream).map(Stream::usage).unwrap_or_default()
    }

    pub(crate) fn total(&self) -> Usage {
        self.streams.values().map(Stream::usage).fold(Usage::default(), |sum, one| Usage {
            bytes: sum.bytes.saturating_add(one.bytes),
            segments: sum.segments.saturating_add(one.segments),
        })
    }
}
