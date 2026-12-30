//! What a receiver of one RTP stream counts, for the report block of an RTCP
//! receiver report (RFC 3550 6.4.1, and A.1 for the sequence numbers, A.3 for
//! the loss, A.8 for the jitter).
//!
//! It is fed every packet at the instant it was read from the network, never
//! after a queue or a reorder buffer: the jitter it reports is the network's,
//! and a sender (FFmpeg, gortsplib, a hardware encoder) adapts its rate to
//! these numbers.

use std::num::NonZeroU32;
use std::time::{Duration, Instant, SystemTime};

/// A packet whose sequence number is this far behind the highest (and not a
/// restart) is a late arrival, not a wrap of the 16-bit counter (A.1's
/// `MAX_MISORDER`).
const MAX_MISORDER: u16 = 100;

/// A jump forward of more than this many packets is a source that restarted
/// its counter (A.1's `MAX_DROPOUT`).
const MAX_DROPOUT: u16 = 3000;

/// Seconds between 1900 (NTP) and 1970 (Unix).
const NTP_UNIX_OFFSET: u64 = 2_208_988_800;

/// One report block, as RFC 3550 6.4.1 lays it out apart from the SSRC of the
/// source it is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Block {
    /// Fraction lost since the last block, in 256ths.
    pub fraction_lost: u8,
    /// Packets expected less packets received since the start (negative when
    /// there were duplicates), clamped to 24 bits signed.
    pub cumulative_lost: i32,
    /// The highest sequence number received, with its cycle count.
    pub highest_seq: u32,
    /// The interarrival jitter, in clock units.
    pub jitter: u32,
    /// The middle 32 bits of the NTP time of the last sender report, 0 for none.
    pub last_sr: u32,
    /// Time since that report, in 1/65536 s.
    pub delay_since_sr: u32,
}

/// A source's reception, from its first packet on.
#[derive(Debug)]
pub struct Reception {
    clock_rate: NonZeroU32,
    started: Instant,
    base_seq: u32,
    max_seq: u16,
    cycles: u32,
    received: u32,
    expected_prior: u32,
    received_prior: u32,
    /// Packets that were no part of the stream: a restart's first, a stray.
    bad_seq: Option<u32>,
    transit: Option<i64>,
    jitter: f64,
    /// The last sender report: when it came, and its NTP middle word.
    last_sr: Option<(Instant, u32)>,
    first: bool,
}

impl Reception {
    /// A reception of a stream clocked at `clock_rate`.
    pub fn new(clock_rate: NonZeroU32, now: Instant) -> Self {
        Self {
            clock_rate,
            started: now,
            base_seq: 0,
            max_seq: 0,
            cycles: 0,
            received: 0,
            expected_prior: 0,
            received_prior: 0,
            bad_seq: None,
            transit: None,
            jitter: 0.0,
            last_sr: None,
            first: true,
        }
    }

    /// Whether a packet has been counted.
    pub fn started(&self) -> bool {
        !self.first
    }

    /// Counts one packet: its sequence number, its RTP timestamp, and when
    /// it came off the network. `false` for a packet that is not counted
    /// (a stray far from the stream; the next one in sequence restarts it).
    pub fn packet(&mut self, seq: u16, timestamp: u32, at: Instant) -> bool {
        if self.first {
            self.first = false;
            self.init(seq);
            self.received = 1;
            self.arrival(timestamp, at);
            return true;
        }
        let delta = seq.wrapping_sub(self.max_seq);
        if delta < MAX_DROPOUT {
            // In order, with a gap perhaps.
            if seq < self.max_seq {
                self.cycles = self.cycles.wrapping_add(1 << 16);
            }
            self.max_seq = seq;
        } else if delta <= u16::MAX - MAX_MISORDER {
            // A big jump: a restart, once two in a row agree (A.1).
            if self.bad_seq == Some(u32::from(seq)) {
                self.init(seq);
                self.received = 0;
                self.expected_prior = 0;
                self.received_prior = 0;
            } else {
                self.bad_seq = Some(u32::from(seq.wrapping_add(1)));
                return false;
            }
        }
        // Else a duplicate or a late one: counted received, not the highest.
        self.received = self.received.wrapping_add(1);
        self.arrival(timestamp, at);
        true
    }

    fn init(&mut self, seq: u16) {
        self.base_seq = u32::from(seq);
        self.max_seq = seq;
        self.cycles = 0;
        self.bad_seq = None;
    }

    fn arrival(&mut self, timestamp: u32, at: Instant) {
        let elapsed = at.saturating_duration_since(self.started).as_secs_f64();
        let arrival = (elapsed * f64::from(self.clock_rate.get())) as i64;
        let transit = arrival.wrapping_sub(i64::from(timestamp));
        if let Some(previous) = self.transit.replace(transit) {
            let d = transit.wrapping_sub(previous).unsigned_abs() as f64;
            // A restart of the sender's timestamps is not jitter.
            if d < f64::from(self.clock_rate.get()) * 5.0 {
                self.jitter += (d - self.jitter) / 16.0;
            }
        }
    }

    /// A sender report of this stream arrived at `at`: its NTP time, for the
    /// last-SR and delay fields of the next block.
    pub fn sender_report(&mut self, ntp: SystemTime, at: Instant) {
        let Ok(unix) = ntp.duration_since(SystemTime::UNIX_EPOCH) else { return };
        let secs = unix.as_secs().wrapping_add(NTP_UNIX_OFFSET);
        let frac = (u64::from(unix.subsec_nanos()) << 32) / 1_000_000_000;
        // The middle 32 bits: the low 16 of the seconds and the high 16 of the fraction.
        let middle = (((secs & 0xffff) << 16) | ((frac >> 16) & 0xffff)) as u32;
        self.last_sr = Some((at, middle));
    }

    /// The same, for a report that carries the NTP time as the wire does.
    pub fn sender_report_ntp(&mut self, seconds: u32, fraction: u32, at: Instant) {
        let middle = ((seconds & 0xffff) << 16) | (fraction >> 16);
        self.last_sr = Some((at, middle));
    }

    /// Packets expected so far: the sequence span from the first.
    pub fn expected(&self) -> u32 {
        self.cycles.wrapping_add(u32::from(self.max_seq)).wrapping_sub(self.base_seq).wrapping_add(1)
    }

    /// Packets counted so far.
    pub fn received(&self) -> u32 {
        self.received
    }

    /// The interarrival jitter, in clock units.
    pub fn jitter(&self) -> u32 {
        self.jitter.min(f64::from(u32::MAX)) as u32
    }

    /// The block for the interval since the last one (A.3), at `now`.
    pub fn block(&mut self, now: Instant) -> Block {
        let expected = self.expected();
        let lost = i64::from(expected) - i64::from(self.received);
        let cumulative_lost = lost.clamp(-0x80_0000, 0x7f_ffff) as i32;
        let expected_interval = expected.wrapping_sub(self.expected_prior);
        self.expected_prior = expected;
        let received_interval = self.received.wrapping_sub(self.received_prior);
        self.received_prior = self.received;
        let lost_interval = i64::from(expected_interval) - i64::from(received_interval);
        let fraction_lost = if expected_interval == 0 || lost_interval <= 0 {
            0
        } else {
            ((lost_interval << 8) / i64::from(expected_interval)).clamp(0, 255) as u8
        };
        let (last_sr, delay_since_sr) = match self.last_sr {
            Some((at, middle)) => {
                let delay: Duration = now.saturating_duration_since(at);
                (middle, (delay.as_secs_f64() * 65536.0).min(f64::from(u32::MAX)) as u32)
            }
            None => (0, 0),
        };
        Block {
            fraction_lost,
            cumulative_lost,
            highest_seq: self.cycles.wrapping_add(u32::from(self.max_seq)),
            jitter: self.jitter(),
            last_sr,
            delay_since_sr,
        }
    }
}

#[cfg(test)]
#[path = "reception_tests.rs"]
mod tests;
