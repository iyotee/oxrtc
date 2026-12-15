//! Finding the packets' alignment: which stride, and where.

use super::{Demuxer, SYNC};

/// The distances between packets' first bytes: plain, M2TS (a four-byte
/// `TP_extra_header` in front of each) and with Reed-Solomon parity (16
/// bytes behind each).
const STRIDES: [usize; 3] = [188, 192, 204];

/// Sync bytes in a row that make a stride believed when nothing was known.
const FIRST: usize = 5;

/// Sync bytes in a row that make the stride that was lost believed again.
const AGAIN: usize = 3;

/// What a candidate's following sync bytes say.
enum Probe {
    Yes,
    No,
    /// The data ends before the count is reached, `n` further sync bytes seen.
    More(usize),
}

/// Where the sync bytes the stride makes are, from a candidate at `at`.
fn probe(data: &[u8], at: usize, stride: usize, count: usize) -> Probe {
    for k in 1..count {
        match data.get(at + k * stride) {
            Some(&SYNC) => {}
            Some(_) => return Probe::No,
            None => return Probe::More(k - 1),
        }
    }
    Probe::Yes
}

/// What a search found.
pub(super) enum Scan {
    /// The alignment, at this offset.
    Locked(usize),
    /// Nothing decided yet: keep the bytes from this offset.
    Wait(usize),
}

impl Demuxer {
    /// Looks for the alignment in `data` from `from`. Bytes passed over are
    /// counted. A candidate that more bytes would decide is waited for, unless
    /// `end` says none come: then one more sync byte in place is enough.
    pub(super) fn scan(&mut self, data: &[u8], from: usize, end: bool) -> Scan {
        let mut i = from;
        loop {
            let Some(offset) = data.get(i..).and_then(|d| d.iter().position(|b| *b == SYNC)) else {
                self.sink.counters.skipped_bytes += data.len().saturating_sub(i) as u64;
                return Scan::Wait(data.len());
            };
            let at = i + offset;
            self.sink.counters.skipped_bytes += offset as u64;
            let mut waiting = false;
            let mut tries = Vec::with_capacity(4);
            if let Some(stride) = self.resync {
                tries.push((stride, AGAIN));
            }
            tries.extend(STRIDES.iter().map(|s| (*s, FIRST)));
            for (stride, count) in tries {
                match probe(data, at, stride, count) {
                    Probe::Yes => {
                        self.stride = Some(stride);
                        self.resync = None;
                        return Scan::Locked(at);
                    }
                    Probe::More(seen) if end && seen >= 1 => {
                        self.stride = Some(stride);
                        self.resync = None;
                        return Scan::Locked(at);
                    }
                    Probe::More(_) if !end => waiting = true,
                    _ => {}
                }
            }
            if waiting {
                return Scan::Wait(at);
            }
            self.sink.counters.skipped_bytes += 1;
            i = at + 1;
        }
    }
}
