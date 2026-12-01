//! What arrives on the microphone's line, before it is given to the speaker's
//! line: its size, its rate and its clock are checked and bounded here, so
//! that a page cannot make this server carry more than a person talks.
//!
//! The bounds (THREAT_MODEL.md, "a browser's microphone"):
//!
//! - a packet's payload is at most [`MAX_PAYLOAD`] bytes (an Opus or G.711
//!   packet of a talker is well under 400; a browser never sends more than
//!   the path's MTU), larger is dropped and counted;
//! - at most [`RATE_NUMERATOR`] seconds of sound for every second that passes
//!   (2 x real time), with a burst of [`BURST_MS`]: a page that sends faster
//!   (a file pushed through a crafted peer) loses the excess, counted;
//! - an Opus packet that does not say how long it lasts (RFC 6716's table of
//!   contents) is malformed and dropped, so no later bound is computed from
//!   garbage;
//! - the line's clock is the first packet's: `pts` counts from 0 in the
//!   codec's clock, and a jump of more than [`MAX_GAP_MS`] or a step back (a
//!   page that replaced its track starts a new RTP clock) continues from the
//!   last packet's end instead, so the speaker's side never sees a clock that
//!   leaps.

use std::time::{Duration, Instant};

use oxrtc_core::Codec;

/// The longest payload kept, in bytes.
pub const MAX_PAYLOAD: usize = 1200;

/// Seconds of sound accepted per second of wall clock.
pub const RATE_NUMERATOR: u32 = 2;

/// The sound a page may send at once beyond the rate, in milliseconds.
pub const BURST_MS: u64 = 1000;

/// The longest silence a clock may jump over and still be the same talker.
pub const MAX_GAP_MS: u64 = 10_000;

/// The longest packet an Opus table of contents may announce, in milliseconds
/// (6 frames of 20 ms: libopus's own bound is 120).
pub const MAX_PACKET_MS: u32 = 120;

/// Why a packet was not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dropped {
    /// Empty, or longer than [`MAX_PAYLOAD`].
    Size,
    /// Faster than [`RATE_NUMERATOR`] x real time.
    Rate,
    /// A codec this server does not receive, or an Opus packet that does not
    /// parse.
    Malformed,
}

/// A packet that passed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Taken {
    /// In the codec's clock, from 0 at the line's first packet.
    pub pts: i64,
    /// The sound it holds, in milliseconds.
    pub ms: u32,
}

/// Counters of one microphone line, read at the session's end.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct IngestStats {
    /// Packets taken.
    pub taken: u64,
    /// Dropped for their size.
    pub oversize: u64,
    /// Dropped for the rate.
    pub too_fast: u64,
    /// Dropped as malformed.
    pub malformed: u64,
    /// Times the clock was continued after a jump or a step back.
    pub rebased: u64,
}

/// The checks of one line.
#[derive(Debug)]
pub struct Ingest {
    credit_ms: f64,
    at: Option<Instant>,
    last: Option<(u64, i64, i64)>,
    stats: IngestStats,
}

impl Default for Ingest {
    fn default() -> Self {
        Self::new()
    }
}

impl Ingest {
    /// A line that has seen nothing; its first burst is allowed in full.
    pub fn new() -> Self {
        Self { credit_ms: BURST_MS as f64, at: None, last: None, stats: IngestStats::default() }
    }

    /// What the line has counted.
    pub fn stats(&self) -> IngestStats {
        self.stats
    }

    /// Checks a packet of `codec`, whose RTP timestamp (extended, in the
    /// codec's clock of `clock_rate` Hz) is `time`, that arrived at `now`.
    pub fn check(
        &mut self,
        now: Instant,
        codec: Codec,
        clock_rate: u32,
        time: u64,
        payload: &[u8],
    ) -> Result<Taken, Dropped> {
        if payload.is_empty() || payload.len() > MAX_PAYLOAD {
            self.stats.oversize = self.stats.oversize.saturating_add(1);
            return Err(Dropped::Size);
        }
        let Some(ms) = packet_ms(codec, payload) else {
            self.stats.malformed = self.stats.malformed.saturating_add(1);
            return Err(Dropped::Malformed);
        };
        self.refill(now);
        if self.credit_ms < f64::from(ms) {
            self.stats.too_fast = self.stats.too_fast.saturating_add(1);
            return Err(Dropped::Rate);
        }
        self.credit_ms -= f64::from(ms);
        let ticks = i64::from(ms).saturating_mul(i64::from(clock_rate)) / 1000;
        let pts = self.place(time, ticks, clock_rate);
        self.stats.taken = self.stats.taken.saturating_add(1);
        Ok(Taken { pts, ms })
    }

    fn refill(&mut self, now: Instant) {
        if let Some(before) = self.at {
            let elapsed = now.saturating_duration_since(before).min(Duration::from_secs(3600));
            self.credit_ms =
                (self.credit_ms + elapsed.as_secs_f64() * 1000.0 * f64::from(RATE_NUMERATOR)).min(BURST_MS as f64);
        }
        self.at = Some(now);
    }

    /// The packet's `pts`: its time from the first packet's, unless the clock
    /// jumped or stepped back, then the end of the last packet.
    fn place(&mut self, time: u64, ticks: i64, clock_rate: u32) -> i64 {
        let Some((last_time, last_pts, last_ticks)) = self.last else {
            self.last = Some((time, 0, ticks));
            return 0;
        };
        let max_gap = u64::from(clock_rate).saturating_mul(MAX_GAP_MS) / 1000;
        let pts = match time.checked_sub(last_time) {
            Some(delta) if delta <= max_gap => last_pts.saturating_add(i64::try_from(delta).unwrap_or(i64::MAX)),
            _ => {
                self.stats.rebased = self.stats.rebased.saturating_add(1);
                last_pts.saturating_add(last_ticks)
            }
        };
        self.last = Some((time, pts, ticks));
        pts
    }
}

/// How long the packet lasts, in milliseconds; `None` for what is not a
/// packet of `codec`. G.711 is one byte a sample at 8 kHz.
pub fn packet_ms(codec: Codec, payload: &[u8]) -> Option<u32> {
    match codec {
        Codec::Pcma | Codec::Pcmu => u32::try_from(payload.len()).ok().map(|n| n / 8).filter(|ms| *ms > 0),
        Codec::Opus => opus_ms(payload),
        _ => None,
    }
}

/// The duration an Opus packet announces in its table of contents (RFC 6716
/// section 3.1): the frame's size by its configuration, times the frame count.
/// `None` for an empty packet, one that claims more than [`MAX_PACKET_MS`] or
/// one whose frame count byte is missing.
pub fn opus_ms(packet: &[u8]) -> Option<u32> {
    let toc = *packet.first()?;
    let config = toc >> 3;
    // Tenths of a millisecond: 2.5 ms is the shortest frame.
    let tenths: u32 = match config {
        0 | 4 | 8 => 100,
        1 | 5 | 9 => 200,
        2 | 6 | 10 => 400,
        3 | 7 | 11 => 600,
        12 | 14 => 100,
        13 | 15 => 200,
        _ => match config & 3 {
            0 => 25,
            1 => 50,
            2 => 100,
            _ => 200,
        },
    };
    let frames: u32 = match toc & 3 {
        0 => 1,
        1 | 2 => 2,
        _ => u32::from(*packet.get(1)? & 0x3f),
    };
    if frames == 0 {
        return None;
    }
    let ms = tenths.checked_mul(frames)?.div_ceil(10);
    (ms <= MAX_PACKET_MS).then_some(ms)
}

#[cfg(test)]
#[path = "mic_ingest_tests.rs"]
mod tests;
