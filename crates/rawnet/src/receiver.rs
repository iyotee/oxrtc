//! What a listening RTP source does with each datagram before a depacketizer
//! sees it: validate the header, tell the tracks apart by payload type, lock
//! each track to the first sender of the run, put reordered packets back in
//! order inside a bounded window, count what is lost, and shed what comes
//! faster than a ceiling.
//!
//! No clock and no socket in here: the caller passes the time of each
//! datagram, so the whole of it is a state machine a test and a fuzz target
//! drive with bytes. MediaMTX 1.21.3 reorders and counts losses the same way
//! (its `rtpreorderer`, `counterdumper`) and tells media apart by payload
//! type; it does not lock a sender, so anyone who can send to the port can
//! inject into the stream. Here a second SSRC on a payload type is ignored
//! until the first has been silent for [`LOCK_RELEASE`].

use std::net::SocketAddr;
use std::num::NonZeroU32;
use std::time::{Duration, Instant};

use oxrtc_depacketize::Jitter;

/// Packets a reorder window holds before it gives up waiting for the missing one.
pub const REORDER_PACKETS: usize = 32;
/// How long a packet waits for the one before it.
pub const REORDER_WAIT: Duration = Duration::from_millis(100);
/// A track's sender is forgotten after this long without a packet: an encoder
/// that restarts is taken, one that is spoofed while the real one talks is not.
pub const LOCK_RELEASE: Duration = Duration::from_secs(2);
/// A jump of the sequence number beyond this many packets, either way, is a
/// sender starting over (or garbage), not a loss to count.
const MAX_GAP: u16 = 3000;
/// The length of an RTP header without extensions.
const FIXED_HEADER: usize = 12;

/// What a receiver has counted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    /// Media packets accepted.
    pub packets: u64,
    /// Packets that never came, by their sequence numbers.
    pub lost: u64,
    /// RTCP packets sent to the media port (read for nothing).
    pub control: u64,
    /// Packets that came after a later one and were put back in order.
    pub reordered: u64,
    /// Packets that came twice.
    pub duplicate: u64,
    /// Packets that came after their gap was given up.
    pub late: u64,
    /// Datagrams dropped: not RTP, a payload type nobody asked for, another
    /// sender than the locked one, or over the packets-a-second ceiling.
    pub dropped: u64,
    /// Of `dropped`, the ones over the ceiling.
    pub shed: u64,
}

/// A second sender took over a track after the first fell silent: the caller
/// starts the run again, its depacketizers' clocks are the old sender's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NewSender {
    /// The track index the caller gave.
    pub track: usize,
}

/// A packet held for its predecessors.
#[derive(Debug)]
struct Held {
    seq: u16,
    at: Instant,
    data: Vec<u8>,
}

/// One track's state.
#[derive(Debug)]
struct Lane {
    /// The caller's index of the track.
    track: usize,
    pt: u8,
    /// The sender this track is locked to: SSRC, last packet, address.
    lock: Option<(u32, Instant, SocketAddr)>,
    /// The next sequence number in order, once a first packet came.
    expected: Option<u16>,
    /// Packets that came ahead of `expected`, ascending from it.
    held: Vec<Held>,
    /// Bit `i` is set when the packet `expected - 1 - i` was delivered.
    recent: u64,
    /// The extended timestamp, for the jitter.
    extended: Option<(u32, i64)>,
    clock_rate: NonZeroU32,
    jitter: Jitter,
}

/// The receiver of one socket.
#[derive(Debug)]
pub struct Receiver {
    lanes: Vec<Lane>,
    max_pps: u32,
    window: (Option<Instant>, u32),
    counts: Counts,
}

/// A parsed RTP header: payload type, sequence number, timestamp, SSRC.
fn header(data: &[u8]) -> Option<(u8, u16, u32, u32)> {
    let first = *data.first()?;
    let pt = data.get(1)? & 0x7f;
    if data.len() < FIXED_HEADER || first >> 6 != 2 {
        return None;
    }
    let mut end = FIXED_HEADER + 4 * usize::from(first & 0x0f);
    if first & 0x10 != 0 {
        let words = u16::from_be_bytes([*data.get(end + 2)?, *data.get(end + 3)?]);
        end += 4 + 4 * usize::from(words);
    }
    let padding = if first & 0x20 != 0 { usize::from(*data.last()?) } else { 0 };
    if end.checked_add(padding)? > data.len() || (first & 0x20 != 0 && padding == 0) {
        return None;
    }
    let word = |at: usize| {
        Some(u32::from_be_bytes([*data.get(at)?, *data.get(at + 1)?, *data.get(at + 2)?, *data.get(at + 3)?]))
    };
    Some((pt, u16::from_be_bytes([*data.get(2)?, *data.get(3)?]), word(4)?, word(8)?))
}

impl Receiver {
    /// A receiver of the tracks `(caller's index, payload type, clock rate)`
    /// that sheds more than `max_pps` datagrams a second.
    pub fn new(tracks: &[(usize, u8, NonZeroU32)], max_pps: u32) -> Self {
        let lanes = tracks
            .iter()
            .map(|&(track, pt, clock_rate)| Lane {
                track,
                pt,
                lock: None,
                expected: None,
                held: Vec::new(),
                recent: 0,
                extended: None,
                clock_rate,
                jitter: Jitter::default(),
            })
            .collect();
        Self { lanes, max_pps, window: (None, 0), counts: Counts::default() }
    }

    /// What has been counted.
    pub fn counts(&self) -> Counts {
        self.counts
    }

    /// The most packets any track holds for a predecessor.
    pub fn held(&self) -> usize {
        self.lanes.iter().map(|lane| lane.held.len()).max().unwrap_or(0)
    }

    /// The sender of the first track that has one.
    pub fn peer(&self) -> Option<SocketAddr> {
        self.lanes.iter().find_map(|lane| lane.lock.map(|(_, _, from)| from))
    }

    /// The mean interarrival jitter of the tracks, in microseconds.
    pub fn jitter_us(&self) -> u64 {
        let measured: Vec<u64> = self.lanes.iter().filter(|l| l.jitter.measured()).map(|l| l.jitter.micros()).collect();
        let count = u64::try_from(measured.len()).unwrap_or(1).max(1);
        measured.iter().sum::<u64>() / count
    }

    /// When the oldest held packet has waited long enough that [`Self::poll`]
    /// has something to do.
    pub fn deadline(&self) -> Option<Instant> {
        self.lanes.iter().filter_map(Lane::oldest).map(|at| at + REORDER_WAIT).min()
    }

    /// Gives up the packets that waited the whole window.
    pub fn poll(&mut self, now: Instant, deliver: &mut impl FnMut(usize, &[u8])) {
        for lane in &mut self.lanes {
            while lane.oldest().is_some_and(|at| now.saturating_duration_since(at) >= REORDER_WAIT) {
                lane.give_up(&mut self.counts, deliver);
            }
        }
    }

    /// One datagram from `from`, read at `now`. Packets that come out in order
    /// are given to `deliver(track, packet)`.
    ///
    /// # Errors
    ///
    /// [`NewSender`] when the track's old sender had been silent for
    /// [`LOCK_RELEASE`] and another one is talking.
    pub fn push(
        &mut self,
        now: Instant,
        from: SocketAddr,
        data: &[u8],
        deliver: &mut impl FnMut(usize, &[u8]),
    ) -> Result<(), NewSender> {
        if self.shed(now) {
            return Ok(());
        }
        // RTCP multiplexed on the media port: sender reports and the like.
        if data.get(1).is_some_and(|b| (200..=204).contains(b)) {
            self.counts.control += 1;
            return Ok(());
        }
        let Some((pt, seq, timestamp, ssrc)) = header(data) else {
            self.counts.dropped += 1;
            return Ok(());
        };
        let Some(lane) = self.lanes.iter_mut().find(|lane| lane.pt == pt) else {
            self.counts.dropped += 1;
            return Ok(());
        };
        match lane.lock {
            None => lane.lock = Some((ssrc, now, from)),
            Some((locked, _, _)) if locked == ssrc => lane.lock = Some((ssrc, now, from)),
            Some((_, seen, _)) if now.saturating_duration_since(seen) >= LOCK_RELEASE => {
                return Err(NewSender { track: lane.track });
            }
            Some(_) => {
                self.counts.dropped += 1;
                return Ok(());
            }
        }
        self.counts.packets += 1;
        lane.arrive(now, timestamp);
        lane.sequence(&mut self.counts, now, seq, data, deliver);
        Ok(())
    }

    /// Whether this datagram is over the ceiling of the current second.
    fn shed(&mut self, now: Instant) -> bool {
        let start = match self.window.0 {
            Some(start) if now.saturating_duration_since(start) < Duration::from_secs(1) => start,
            _ => {
                self.window = (Some(now), 0);
                now
            }
        };
        self.window = (Some(start), self.window.1.saturating_add(1));
        if self.window.1 > self.max_pps {
            self.counts.dropped += 1;
            self.counts.shed += 1;
            return true;
        }
        false
    }
}

impl Lane {
    /// When the packet that has waited longest arrived.
    fn oldest(&self) -> Option<Instant> {
        self.held.iter().map(|held| held.at).min()
    }

    /// The jitter of the packet at its arrival.
    fn arrive(&mut self, now: Instant, timestamp: u32) {
        let extended = match self.extended {
            Some((last, extended)) => extended.saturating_add(i64::from(timestamp.wrapping_sub(last) as i32)),
            None => i64::from(timestamp),
        };
        self.extended = Some((timestamp, extended));
        self.jitter.packet(now, extended, self.clock_rate);
    }

    fn deliver_in_order(&mut self, seq: u16, data: &[u8], deliver: &mut impl FnMut(usize, &[u8])) {
        self.recent = (self.recent << 1) | 1;
        self.expected = Some(seq.wrapping_add(1));
        deliver(self.track, data);
    }

    /// Hands out the held packets that now follow `expected`.
    fn drain(&mut self, deliver: &mut impl FnMut(usize, &[u8])) {
        while self.held.first().is_some_and(|held| Some(held.seq) == self.expected) {
            let held = self.held.remove(0);
            self.deliver_in_order(held.seq, &held.data, deliver);
        }
    }

    /// Stops waiting for what is missing before the oldest held packet.
    fn give_up(&mut self, counts: &mut Counts, deliver: &mut impl FnMut(usize, &[u8])) {
        if self.held.is_empty() {
            return;
        }
        let held = self.held.remove(0);
        let missing = held.seq.wrapping_sub(self.expected.unwrap_or(held.seq));
        counts.lost += u64::from(missing);
        self.recent = self.recent.checked_shl(u32::from(missing)).unwrap_or(0);
        self.deliver_in_order(held.seq, &held.data, deliver);
        self.drain(deliver);
    }

    fn sequence(
        &mut self,
        counts: &mut Counts,
        now: Instant,
        seq: u16,
        data: &[u8],
        deliver: &mut impl FnMut(usize, &[u8]),
    ) {
        let Some(expected) = self.expected else {
            self.deliver_in_order(seq, data, deliver);
            return;
        };
        let ahead = seq.wrapping_sub(expected);
        if ahead == 0 {
            self.deliver_in_order(seq, data, deliver);
            self.drain(deliver);
        } else if ahead < 0x8000 {
            if ahead > MAX_GAP {
                self.start_over(seq, data, deliver);
            } else if usize::from(ahead) >= REORDER_PACKETS {
                // Further ahead than the window reaches: what is missing
                // before it will not come.
                while !self.held.is_empty() {
                    self.give_up(counts, deliver);
                }
                let skipped = seq.wrapping_sub(self.expected.unwrap_or(seq));
                counts.lost += u64::from(skipped);
                self.recent = self.recent.checked_shl(u32::from(skipped)).unwrap_or(0);
                self.deliver_in_order(seq, data, deliver);
            } else if self.held.iter().any(|held| held.seq == seq) {
                counts.duplicate += 1;
            } else {
                counts.reordered += 1;
                let at = self
                    .held
                    .iter()
                    .position(|held| held.seq.wrapping_sub(expected) > ahead)
                    .unwrap_or(self.held.len());
                self.held.insert(at, Held { seq, at: now, data: data.to_vec() });
                if self.held.len() >= REORDER_PACKETS {
                    self.give_up(counts, deliver);
                }
            }
        } else {
            let behind = expected.wrapping_sub(seq);
            if behind > MAX_GAP {
                self.start_over(seq, data, deliver);
            } else if behind <= 64 && self.recent >> (behind - 1) & 1 == 1 {
                counts.duplicate += 1;
            } else {
                counts.late += 1;
            }
        }
    }

    /// The sequence numbers jumped further than a loss explains: the sender
    /// started over. What was held is let go in order and counting begins anew.
    fn start_over(&mut self, seq: u16, data: &[u8], deliver: &mut impl FnMut(usize, &[u8])) {
        for held in std::mem::take(&mut self.held) {
            deliver(self.track, &held.data);
        }
        self.recent = 0;
        self.deliver_in_order(seq, data, deliver);
    }
}

#[cfg(test)]
#[path = "receiver_tests.rs"]
mod tests;
