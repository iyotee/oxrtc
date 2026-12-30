//! The headers of a store's files: from the cache, else read now, a few at
//! once.

use std::sync::atomic::{AtomicUsize, Ordering};

use super::{File, Store};
use crate::header::Header;

impl Store {
    /// What each of `files` says, from the cache or read now.
    pub(super) fn headers(&self, files: &[File]) -> Vec<Option<Header>> {
        let mut headers = vec![None; files.len()];
        let mut missing = Vec::new();
        {
            let mut state = self.state();
            for (at, (file, header)) in files.iter().zip(&mut headers).enumerate() {
                match state.cache.get(&file.path, file.bytes, file.modified) {
                    Some(held) => *header = held,
                    None => missing.push((at, file)),
                }
            }
        }
        if missing.is_empty() {
            return headers;
        }
        let read = self.read(&missing);
        let mut state = self.state();
        for ((at, file), found) in missing.into_iter().zip(read) {
            state.cache.insert(file.path.clone(), file.bytes, file.modified, found);
            if let Some(header) = headers.get_mut(at) {
                *header = found;
            }
        }
        drop(state);
        headers
    }

    /// Reads `files`, the calling thread and as many helpers as are spare.
    fn read(&self, files: &[(usize, &File)]) -> Vec<Option<Header>> {
        self.reads.fetch_add(files.len() as u64, Ordering::Relaxed);
        let wanted = files.len().saturating_sub(1);
        let taken = {
            let mut state = self.state();
            let taken = state.helpers.min(wanted);
            state.helpers -= taken;
            taken
        };
        let next = AtomicUsize::new(0);
        let work = || {
            let mut read = Vec::new();
            loop {
                let at = next.fetch_add(1, Ordering::Relaxed);
                let Some((_, file)) = files.get(at) else { return read };
                read.push((at, self.probe.probe(&file.path)));
            }
        };
        let mut read = std::thread::scope(|scope| {
            let helpers: Vec<_> =
                (0..taken).filter_map(|_| std::thread::Builder::new().spawn_scoped(scope, work).ok()).collect();
            let mut read = work();
            for helper in helpers {
                read.extend(helper.join().unwrap_or_default());
            }
            read
        });
        self.state().helpers += taken;
        // A helper that died leaves its files unread.
        let mut headers = vec![None; files.len()];
        for (at, header) in read.drain(..) {
            if let Some(slot) = headers.get_mut(at) {
                *slot = header;
            }
        }
        headers
    }
}
