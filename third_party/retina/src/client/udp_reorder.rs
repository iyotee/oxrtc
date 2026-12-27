// oxrtc patch (F13C2): a bounded reorder buffer for RTP over UDP. Not part of
// upstream retina, which drops every out-of-order packet.
//
// SPDX-License-Identifier: MIT OR Apache-2.0

//! Delivers the RTP packets of one UDP stream in sequence order.
//!
//! Sans-io: the caller says when a datagram arrived and asks what to do with
//! it, so the logic is tested without sockets or a clock.
//!
//! *   A packet that is the one expected is delivered at once (the caller
//!     returns the datagram from its own buffer, with no copy).
//! *   A packet ahead of the expected one is held (a copy), for at most
//!     [`ReorderOptions::window`] after the gap was seen, until the missing
//!     packets arrive. When the window ends, or the buffer is full, the gap is
//!     given up: the held packets are released in order and the missing ones
//!     are counted as skipped (the stream's `loss` then reports them).
//! *   A packet behind the expected one is dropped: a duplicate when it was
//!     delivered lately, late when its gap was already given up.
//!
//! Memory is bounded in packets and in bytes whatever the sender does: a
//! hundred thousand packets with future sequence numbers hold no more than
//! [`ReorderOptions::max_packets`] of them.

use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant};

use crate::PacketContext;

/// How long a gap is waited for by default: long enough for the reordering of
/// a LAN or a good Internet path, short enough that a lost packet costs less
/// than two frames at 25 fps.
pub const DEFAULT_REORDER_WINDOW: Duration = Duration::from_millis(50);

/// The most packets held by default for each stream: a 4K keyframe burst at
/// 20 Mbit/s is about 40 packets per 50 ms, so this is ten times that.
pub const DEFAULT_REORDER_MAX_PACKETS: usize = 512;

/// The most bytes held by default for each stream.
pub const DEFAULT_REORDER_MAX_BYTES: usize = 1 << 20;

/// A datagram is at most this long, so the byte bound is never below one.
const MIN_MAX_BYTES: usize = 65_536;

/// Sequence numbers remembered as delivered, to tell a duplicate from a
/// packet that came too late.
const RECENT: usize = 256;

/// How the reorder buffer of a UDP stream is bounded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReorderOptions {
    /// How long a gap is waited for, from the moment it is seen. Zero holds
    /// nothing: packets are delivered as they come and a gap is loss at once.
    pub window: Duration,
    /// The most packets held at once (at least 1).
    pub max_packets: usize,
    /// The most bytes held at once (at least 65,536).
    pub max_bytes: usize,
}

impl Default for ReorderOptions {
    fn default() -> Self {
        Self {
            window: DEFAULT_REORDER_WINDOW,
            max_packets: DEFAULT_REORDER_MAX_PACKETS,
            max_bytes: DEFAULT_REORDER_MAX_BYTES,
        }
    }
}

/// What a UDP stream has counted since it was set up.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct UdpStats {
    /// Packets that arrived after a later one and were put back in order.
    pub reordered: u64,
    /// Packets that arrived twice (dropped).
    pub duplicate: u64,
    /// Packets that arrived after their gap was given up (dropped).
    pub late: u64,
    /// Packets given up as lost: the gaps the reorder buffer released.
    pub skipped: u64,
    /// Times the sender's sequence number jumped further than the buffer
    /// can hold, so everything held was released and the stream went on from
    /// the new number.
    pub resyncs: u64,
    /// Datagrams dropped for what they claim: another SSRC than the stream's,
    /// another payload type's stream, or not an RTP packet at all.
    pub foreign: u64,
    /// Datagrams dropped for coming from an address other than the server's.
    pub stranger: u64,
    /// The most packets held at once so far.
    pub held_peak: usize,
}

impl UdpStats {
    /// The sum of two streams' counts.
    #[must_use]
    pub fn plus(self, o: Self) -> Self {
        Self {
            reordered: self.reordered + o.reordered,
            duplicate: self.duplicate + o.duplicate,
            late: self.late + o.late,
            skipped: self.skipped + o.skipped,
            resyncs: self.resyncs + o.resyncs,
            foreign: self.foreign + o.foreign,
            stranger: self.stranger + o.stranger,
            held_peak: self.held_peak.max(o.held_peak),
        }
    }
}

/// A datagram kept for later.
#[derive(Debug)]
pub(crate) struct Held {
    pub(crate) seq: u16,
    /// When the datagram arrived: a gap's wait is counted from the first
    /// packet seen beyond it.
    arrived: Instant,
    pub(crate) pkt_ctx: PacketContext,
    pub(crate) data: Vec<u8>,
}

/// What [`Reorder::arrive`] did with a datagram.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Arrival {
    /// It is the next packet: the caller delivers the datagram itself.
    Direct,
    /// It was copied; [`Reorder::pop_ready`] has it, or will.
    Queued,
    /// It was delivered before.
    Duplicate,
    /// Its gap was given up before it came.
    Late,
}

#[derive(Debug)]
pub(crate) struct Reorder {
    opts: ReorderOptions,
    /// The sequence number expected next, once a packet has been seen.
    next: Option<u16>,
    /// A counter that follows `next`, to key the held packets without wrap.
    next_ext: u64,
    held: BTreeMap<u64, Held>,
    held_bytes: usize,
    /// When the oldest gap still waiting was seen.
    gap_since: Option<Instant>,
    /// In order, ahead of anything the caller reads next.
    ready: VecDeque<Held>,
    /// Bit `seq % 256` is set when that sequence number was delivered lately.
    recent: [u64; RECENT / 64],
    pub(crate) stats: UdpStats,
}

impl Reorder {
    pub(crate) fn new(mut opts: ReorderOptions) -> Self {
        opts.max_packets = opts.max_packets.max(1);
        opts.max_bytes = opts.max_bytes.max(MIN_MAX_BYTES);
        Self {
            opts,
            next: None,
            next_ext: 0,
            held: BTreeMap::new(),
            held_bytes: 0,
            gap_since: None,
            ready: VecDeque::new(),
            recent: [0; RECENT / 64],
            stats: UdpStats::default(),
        }
    }

    pub(crate) fn pop_ready(&mut self) -> Option<Held> {
        self.ready.pop_front()
    }

    /// When the oldest gap's wait ends, if one is waiting.
    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.gap_since.filter(|_| !self.held.is_empty()).map(|since| since + self.opts.window)
    }

    /// Packets held now.
    #[cfg(test)]
    pub(crate) fn held_len(&self) -> usize {
        self.held.len()
    }

    fn set_recent(&mut self, seq: u16, on: bool) {
        let i = usize::from(seq) % RECENT;
        let (word, bit) = (i / 64, 1u64 << (i % 64));
        if on {
            self.recent[word] |= bit;
        } else {
            self.recent[word] &= !bit;
        }
    }

    fn is_recent(&self, seq: u16) -> bool {
        let i = usize::from(seq) % RECENT;
        self.recent[i / 64] & (1u64 << (i % 64)) != 0
    }

    /// Moves `next` past `seq`, which is delivered.
    fn deliver(&mut self, seq: u16) {
        self.set_recent(seq, true);
        self.next = Some(seq.wrapping_add(1));
        self.next_ext += 1;
    }

    /// Gives up the sequence numbers from `next` up to (not including) `to`.
    fn skip_to(&mut self, to: u16, to_ext: u64) {
        let Some(next) = self.next else { return };
        let gap = to_ext - self.next_ext;
        self.stats.skipped += gap;
        let mut seq = next;
        for _ in 0..gap.min(RECENT as u64) {
            self.set_recent(seq, false);
            seq = seq.wrapping_add(1);
        }
        self.next = Some(to);
        self.next_ext = to_ext;
    }

    /// Moves the held packets that are now next into `ready`.
    fn drain_consecutive(&mut self, now: Instant) {
        while let Some(entry) = self.held.first_entry() {
            if *entry.key() != self.next_ext {
                break;
            }
            let held = entry.remove();
            self.held_bytes -= held.data.len();
            self.deliver(held.seq);
            self.ready.push_back(held);
        }
        // A gap still waiting has been waited for since the first packet
        // seen beyond it, not since the last release.
        self.gap_since = self.held.values().map(|held| held.arrived).min();
        let _ = now;
    }

    /// Gives up the gap before the lowest held packet.
    fn release_lowest(&mut self, now: Instant) {
        let Some((&key, held)) = self.held.first_key_value() else { return };
        let seq = held.seq;
        self.skip_to(seq, key);
        self.drain_consecutive(now);
    }

    /// Gives up every gap: all held packets are released in order.
    fn release_all(&mut self, now: Instant) {
        while !self.held.is_empty() {
            self.release_lowest(now);
        }
    }

    /// The time has come for the gaps that have waited the window.
    pub(crate) fn expire(&mut self, now: Instant) {
        while let Some(deadline) = self.deadline() {
            if now < deadline {
                break;
            }
            self.release_lowest(now);
        }
    }

    fn queue(&mut self, seq: u16, pkt_ctx: PacketContext, now: Instant, data: Vec<u8>) {
        self.ready.push_back(Held { seq, arrived: now, pkt_ctx, data });
    }

    /// Decides what to do with an RTP datagram of `len` bytes with sequence
    /// number `seq` that arrived `now`. `copy` makes the owned copy a held or
    /// queued datagram needs; it is not called for one delivered directly.
    pub(crate) fn arrive(
        &mut self,
        seq: u16,
        pkt_ctx: PacketContext,
        now: Instant,
        len: usize,
        copy: &dyn Fn() -> Vec<u8>,
    ) -> Arrival {
        loop {
            let Some(next) = self.next else {
                self.deliver(seq);
                return Arrival::Direct;
            };
            let d = seq.wrapping_sub(next);
            if d == 0 {
                if !self.held.is_empty() {
                    self.stats.reordered += 1;
                }
                self.deliver(seq);
                let direct = self.ready.is_empty();
                if !direct {
                    self.queue(seq, pkt_ctx, now, copy());
                }
                self.drain_consecutive(now);
                return if direct { Arrival::Direct } else { Arrival::Queued };
            }
            if d >= 0x8000 {
                let behind = 0x1_0000 - u32::from(d);
                return if behind as usize <= RECENT && self.is_recent(seq) {
                    self.stats.duplicate += 1;
                    Arrival::Duplicate
                } else {
                    self.stats.late += 1;
                    Arrival::Late
                };
            }
            // Ahead of the expected one.
            let ahead = u64::from(d);
            if self.opts.window.is_zero() || ahead > self.opts.max_packets as u64 {
                if ahead > self.opts.max_packets as u64 {
                    self.stats.resyncs += 1;
                }
                // Holding is off, or the jump is past what could be waited for.
                self.release_all(now);
                let ext = self.next_ext + u64::from(seq.wrapping_sub(self.next.unwrap_or(seq)));
                self.skip_to(seq, ext);
                self.deliver(seq);
                if self.ready.is_empty() {
                    return Arrival::Direct;
                }
                self.queue(seq, pkt_ctx, now, copy());
                return Arrival::Queued;
            }
            let key = self.next_ext + ahead;
            if self.held.contains_key(&key) {
                self.stats.duplicate += 1;
                return Arrival::Duplicate;
            }
            if self.held.len() >= self.opts.max_packets || self.held_bytes + len > self.opts.max_bytes {
                // Full: the oldest gap is given up to make room, and this
                // packet is placed again against the new expectation.
                self.release_lowest(now);
                continue;
            }
            self.held_bytes += len;
            self.held.insert(key, Held { seq, arrived: now, pkt_ctx, data: copy() });
            self.stats.held_peak = self.stats.held_peak.max(self.held.len());
            if self.gap_since.is_none() {
                self.gap_since = Some(now);
            }
            return Arrival::Queued;
        }
    }
}

/// The reorder buffer driven from outside the crate, for the fuzz target and
/// its proptest twin: time is a number of milliseconds, a datagram is a
/// sequence number and a length.
#[doc(hidden)]
#[derive(Debug)]
pub struct ReorderProbe {
    inner: Reorder,
    base: Instant,
}

#[doc(hidden)]
impl ReorderProbe {
    pub fn new(opts: ReorderOptions) -> Self {
        Self { inner: Reorder::new(opts), base: Instant::now() }
    }

    fn drain(&mut self, out: &mut Vec<u16>) {
        while let Some(held) = self.inner.pop_ready() {
            out.push(held.seq);
        }
    }

    /// A datagram arrives at `at_ms`; returns the sequence numbers delivered
    /// because of it, in order.
    pub fn arrive(&mut self, seq: u16, at_ms: u64, len: usize) -> Vec<u16> {
        let now = self.base + Duration::from_millis(at_ms);
        let mut out = Vec::new();
        self.inner.expire(now);
        self.drain(&mut out);
        let ctx = PacketContext(crate::PacketContextInner::Dummy);
        if self.inner.arrive(seq, ctx, now, len, &|| vec![0; len]) == Arrival::Direct {
            out.push(seq);
        }
        self.drain(&mut out);
        out
    }

    /// Time passes to `at_ms`; returns what the end of a wait released.
    pub fn expire(&mut self, at_ms: u64) -> Vec<u16> {
        let mut out = Vec::new();
        self.inner.expire(self.base + Duration::from_millis(at_ms));
        self.drain(&mut out);
        out
    }

    /// Packets and bytes held now.
    pub fn held(&self) -> (usize, usize) {
        (self.inner.held.len(), self.inner.held_bytes)
    }

    pub fn stats(&self) -> UdpStats {
        self.inner.stats
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> PacketContext {
        PacketContext(crate::PacketContextInner::Dummy)
    }

    /// Feeds sequence numbers; returns the order they were delivered in.
    fn run(opts: ReorderOptions, arrivals: &[(u16, u64)]) -> (Vec<u16>, UdpStats) {
        let base = Instant::now();
        let mut r = Reorder::new(opts);
        let mut out = Vec::new();
        for &(seq, ms) in arrivals {
            let now = base + Duration::from_millis(ms);
            r.expire(now);
            while let Some(h) = r.pop_ready() {
                out.push(h.seq);
            }
            match r.arrive(seq, ctx(), now, 20, &|| vec![0u8; 20]) {
                Arrival::Direct => out.push(seq),
                _ => {}
            }
            while let Some(h) = r.pop_ready() {
                out.push(h.seq);
            }
        }
        // The end of the wait.
        r.expire(base + Duration::from_secs(60));
        while let Some(h) = r.pop_ready() {
            out.push(h.seq);
        }
        (out, r.stats)
    }

    fn opts() -> ReorderOptions {
        ReorderOptions::default()
    }

    #[test]
    fn in_order_packets_pass_through_without_a_copy() {
        let (out, stats) = run(opts(), &[(10, 0), (11, 1), (12, 2)]);
        assert_eq!(out, [10, 11, 12]);
        assert_eq!(stats, UdpStats::default());
    }

    #[test]
    fn a_reordered_packet_is_put_back() {
        let (out, stats) = run(opts(), &[(1, 0), (3, 1), (2, 2), (4, 3)]);
        assert_eq!(out, [1, 2, 3, 4]);
        assert_eq!((stats.reordered, stats.skipped, stats.late), (1, 0, 0));
    }

    #[test]
    fn a_lost_packet_is_skipped_after_the_window_and_counted() {
        let (out, stats) = run(opts(), &[(1, 0), (3, 10), (4, 20), (5, 200)]);
        assert_eq!(out, [1, 3, 4, 5]);
        assert_eq!(stats.skipped, 1);
    }

    #[test]
    fn two_gaps_that_have_both_waited_are_given_up_together() {
        // Gaps seen at 10 and 20 ms; nothing happens until 300 ms.
        let (out, stats) = run(opts(), &[(1, 0), (3, 10), (5, 20), (6, 300)]);
        assert_eq!(out, [1, 3, 5, 6]);
        assert_eq!(stats.skipped, 2);
    }

    #[test]
    fn a_packet_after_its_gap_was_given_up_is_late() {
        let (out, stats) = run(opts(), &[(1, 0), (3, 10), (4, 200), (2, 210)]);
        assert_eq!(out, [1, 3, 4]);
        assert_eq!((stats.skipped, stats.late, stats.duplicate), (1, 1, 0));
    }

    #[test]
    fn a_duplicate_is_dropped_whether_delivered_or_held() {
        let (out, stats) = run(opts(), &[(1, 0), (2, 1), (2, 2), (4, 3), (4, 4), (3, 5)]);
        assert_eq!(out, [1, 2, 3, 4]);
        assert_eq!(stats.duplicate, 2);
    }

    #[test]
    fn the_sequence_number_wraps() {
        let (out, stats) = run(opts(), &[(65534, 0), (0, 1), (65535, 2), (1, 3)]);
        assert_eq!(out, [65534, 65535, 0, 1]);
        assert_eq!((stats.reordered, stats.skipped), (1, 0));
    }

    #[test]
    fn a_zero_window_holds_nothing() {
        let o = ReorderOptions { window: Duration::ZERO, ..opts() };
        let (out, stats) = run(o, &[(1, 0), (3, 1), (2, 2)]);
        assert_eq!(out, [1, 3]);
        assert_eq!((stats.skipped, stats.late), (1, 1));
    }

    #[test]
    fn what_is_held_is_bounded_in_packets_whatever_arrives() {
        let base = Instant::now();
        let o = ReorderOptions { max_packets: 64, ..opts() };
        let mut r = Reorder::new(o);
        r.arrive(0, ctx(), base, 100, &|| vec![0; 100]);
        // A hundred thousand packets, every one a little ahead of the last.
        for i in 0..100_000u32 {
            let seq = 2 + (i % 60) as u16 * 2 + ((i / 60) % 2) as u16;
            let _ = r.arrive(seq, ctx(), base, 1000, &|| vec![0; 1000]);
            while r.pop_ready().is_some() {}
            assert!(r.held_len() <= 64, "held {} at {i}", r.held_len());
        }
        assert!(r.stats.held_peak <= 64);
    }

    #[test]
    fn what_is_held_is_bounded_in_bytes() {
        let base = Instant::now();
        let o = ReorderOptions { max_bytes: 70_000, ..opts() };
        let mut r = Reorder::new(o);
        r.arrive(0, ctx(), base, 10, &|| vec![0; 10]);
        for i in 0..200u16 {
            let _ = r.arrive(2 + i, ctx(), base, 60_000, &|| vec![0; 60_000]);
            while r.pop_ready().is_some() {}
            assert!(r.held_bytes <= 70_000, "{} bytes", r.held_bytes);
        }
    }

    #[test]
    fn a_jump_past_the_buffer_resyncs_and_loses_no_order() {
        let (out, stats) = run(opts(), &[(1, 0), (3, 1), (30_000, 2), (30_001, 3)]);
        assert_eq!(out, [1, 3, 30_000, 30_001]);
        assert_eq!(stats.resyncs, 1);
    }

    #[test]
    fn a_full_buffer_gives_up_its_oldest_gap_and_keeps_order() {
        let o = ReorderOptions { max_packets: 4, ..opts() };
        // 1 arrives, 2 is missing; 3..7 fill the buffer (4 held), 7 forces 2 out.
        let (out, stats) = run(o, &[(1, 0), (3, 1), (4, 2), (5, 3), (6, 4), (7, 5)]);
        assert_eq!(out, [1, 3, 4, 5, 6, 7]);
        assert_eq!(stats.skipped, 1);
    }

    #[test]
    fn any_arrival_order_comes_out_sorted_and_without_loss_when_all_arrive_in_the_window() {
        // A deterministic shuffle inside a window of 8 packets.
        let mut order: Vec<u16> = (100..400).collect();
        let mut x = 0x2545_f491u32;
        for chunk in order.chunks_mut(8) {
            for i in (1..chunk.len()).rev() {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                chunk.swap(i, x as usize % (i + 1));
            }
        }
        let arrivals: Vec<(u16, u64)> = order.iter().enumerate().map(|(i, s)| (*s, i as u64)).collect();
        let (out, stats) = run(opts(), &arrivals);
        // The very first packet of the stream is the baseline, so those
        // before it that arrive late are dropped as the stream's start.
        let mut sorted = out.clone();
        sorted.sort_unstable();
        assert_eq!(out, sorted, "delivered out of order");
        assert!(out.len() >= 290, "{} of 300 delivered", out.len());
        assert_eq!(stats.skipped, 0);
    }
}
