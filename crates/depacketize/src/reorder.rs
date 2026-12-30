//! A bounded reorder buffer for RTP over UDP: packets come out in sequence
//! order, a late one is put back in its place if it comes soon enough, and a
//! gap that nothing fills is given up on once it has held the stream for a
//! bounded time or a bounded number of packets.
//!
//! The depacketizers take packets in order and count a gap as a loss; UDP
//! swaps neighbours often enough on a busy link that a swap read as a loss
//! drops a whole picture. What the buffer holds is bounded in packets and in
//! time, so a stranger's datagrams can never grow it, and a stream whose
//! sequence numbers jump is restarted rather than waited for.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use bytes::Bytes;

/// A packet further ahead than this is not a reordering: the stream restarted
/// its counter (or this is not the stream).
const MAX_AHEAD: u16 = 1000;

/// What the buffer did, since it was made.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReorderStats {
    /// Packets that were held for a gap before them and released.
    pub reordered: u64,
    /// Packets that came twice.
    pub duplicate: u64,
    /// Packets that came after their place had been given up on.
    pub late: u64,
    /// Packets given up on: a gap nothing filled in time.
    pub lost: u64,
    /// Times the stream's counter jumped and the buffer started again.
    pub restarts: u64,
    /// Packets far from the stream's sequence, dropped (a stray, or the first
    /// of a restart).
    pub strays: u64,
}

/// The buffer.
#[derive(Debug)]
pub struct Reorder {
    max_held: usize,
    window: Duration,
    /// The sequence number due next; `None` before the first packet.
    next: Option<u16>,
    /// Packets ahead of `next`, by how far ahead, with when they came.
    held: BTreeMap<u16, (Instant, Bytes)>,
    /// The sequence number that would confirm a restart.
    probe: Option<u16>,
    stats: ReorderStats,
}

impl Reorder {
    /// A buffer holding at most `max_held` packets, none for longer than
    /// `window`. A `max_held` of 0 passes every packet through at once.
    pub fn new(max_held: usize, window: Duration) -> Self {
        Self { max_held, window, next: None, held: BTreeMap::new(), probe: None, stats: ReorderStats::default() }
    }

    /// What the buffer did.
    pub fn stats(&self) -> ReorderStats {
        self.stats
    }

    /// Packets held now.
    pub fn held(&self) -> usize {
        self.held.len()
    }

    /// When the oldest held packet must be let go, so that a caller can wake
    /// then; `None` while nothing is held.
    pub fn deadline(&self) -> Option<Instant> {
        self.held.values().map(|(at, _)| *at).min().and_then(|oldest| oldest.checked_add(self.window))
    }

    /// Takes one packet with sequence number `seq`, read at `now`; appends to
    /// `out` the packets that are now in order, oldest first.
    pub fn push(&mut self, seq: u16, packet: Bytes, now: Instant, out: &mut Vec<Bytes>) {
        let Some(next) = self.next else {
            self.next = Some(seq.wrapping_add(1));
            out.push(packet);
            return;
        };
        // How far this one is from the one due: 0 on time, then ahead, and
        // from the top of the range down, behind.
        let ahead = seq.wrapping_sub(next);
        if self.max_held == 0 {
            // No buffer: a late or repeated packet is dropped, the rest pass.
            if ahead < 0x8000 {
                self.stats.lost += u64::from(ahead);
                self.next = Some(seq.wrapping_add(1));
                out.push(packet);
            } else {
                self.stats.late += 1;
            }
            return;
        }
        if ahead == 0 {
            self.next = Some(seq.wrapping_add(1));
            out.push(packet);
            self.drain(out);
        } else if ahead < MAX_AHEAD {
            if self.held.contains_key(&seq) {
                self.stats.duplicate += 1;
                return;
            }
            self.held.insert(seq, (now, packet));
            if self.held.len() > self.max_held {
                self.give_up(out);
            }
        } else if ahead >= 0x8000 && ahead.wrapping_neg() <= MAX_AHEAD {
            // Behind what was already let go: too late (or a repeat of it).
            self.stats.late += 1;
        } else {
            // The counter jumped. One stray packet is not a restart: the
            // stream starts again here only when the next one follows it.
            if self.probe == Some(seq) {
                self.probe = None;
                self.stats.restarts += 1;
                self.flush(out);
                self.next = Some(seq.wrapping_add(1));
                out.push(packet);
            } else {
                self.probe = Some(seq.wrapping_add(1));
                self.stats.strays += 1;
            }
        }
    }

    /// Lets go of every held packet that has waited `window` or more by `now`
    /// (and the gaps before them).
    pub fn flush_due(&mut self, now: Instant, out: &mut Vec<Bytes>) {
        while let Some(deadline) = self.deadline() {
            if deadline > now {
                break;
            }
            self.give_up(out);
        }
    }

    /// Lets go of everything held, in order, giving up on every gap.
    pub fn flush(&mut self, out: &mut Vec<Bytes>) {
        while !self.held.is_empty() {
            self.give_up(out);
        }
    }

    /// Gives up on the gap at the front: the nearest held packet becomes the
    /// one due, and it and what follows it in sequence come out.
    fn give_up(&mut self, out: &mut Vec<Bytes>) {
        let Some(next) = self.next else { return };
        let Some(&nearest) = self.held.keys().min_by_key(|seq| seq.wrapping_sub(next)) else { return };
        self.stats.lost += u64::from(nearest.wrapping_sub(next));
        self.next = Some(nearest);
        self.drain(out);
    }

    /// Releases the held packets that are now in sequence.
    fn drain(&mut self, out: &mut Vec<Bytes>) {
        while let Some(next) = self.next {
            let Some((_, packet)) = self.held.remove(&next) else { break };
            self.stats.reordered += 1;
            self.next = Some(next.wrapping_add(1));
            out.push(packet);
        }
    }
}

#[cfg(test)]
#[path = "reorder_tests.rs"]
mod tests;
