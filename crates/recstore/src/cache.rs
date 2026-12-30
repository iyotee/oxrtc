//! The headers already read, by path, good for as long as the file keeps its
//! size and modification time. Bounded: the least recently used go, an eighth
//! at a time, so that making room costs a constant per insertion.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::header::Header;

struct Slot {
    bytes: u64,
    modified: SystemTime,
    header: Option<Header>,
    used: u64,
}

pub(crate) struct Cache {
    cap: usize,
    tick: u64,
    slots: HashMap<PathBuf, Slot>,
}

impl Cache {
    pub(crate) fn new(cap: usize) -> Self {
        Self { cap, tick: 0, slots: HashMap::new() }
    }

    /// What was read of `path` while it had this size and time: `None` when it
    /// has not been, `Some(None)` when it said nothing.
    pub(crate) fn get(&mut self, path: &Path, bytes: u64, modified: SystemTime) -> Option<Option<Header>> {
        self.tick += 1;
        let slot = self.slots.get_mut(path)?;
        if slot.bytes != bytes || slot.modified != modified {
            return None;
        }
        slot.used = self.tick;
        Some(slot.header)
    }

    pub(crate) fn insert(&mut self, path: PathBuf, bytes: u64, modified: SystemTime, header: Option<Header>) {
        self.tick += 1;
        self.slots.insert(path, Slot { bytes, modified, header, used: self.tick });
        if self.slots.len() > self.cap {
            let drop = self.slots.len() - (self.cap - self.cap / 8);
            let mut used: Vec<u64> = self.slots.values().map(|slot| slot.used).collect();
            let (_, last, _) = used.select_nth_unstable(drop - 1);
            let last = *last;
            self.slots.retain(|_, slot| slot.used > last);
        }
    }

    pub(crate) fn remove(&mut self, path: &Path) {
        self.slots.remove(path);
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.slots.len()
    }
}
