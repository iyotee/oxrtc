//! What a talker's RTP packets are read as: the header (RFC 3550 section 5.1),
//! the 32-bit timestamp lengthened to the line's 64-bit clock, and the cap on
//! how much faster than real time a client may send.

use std::time::{Duration, Instant};

/// A packet's parts.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Rtp<'a> {
    pub(crate) payload_type: u8,
    pub(crate) marker: bool,
    pub(crate) timestamp: u32,
    pub(crate) payload: &'a [u8],
}

/// Why a packet is not RTP this server reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Bad {
    TooShort,
    Version,
    Extension,
    Padding,
}

/// Reads one packet: version 2, the CSRC list and the header extension skipped,
/// the padding taken off. An empty payload is a packet (a keep-alive).
pub(crate) fn parse(packet: &[u8]) -> Result<Rtp<'_>, Bad> {
    let (first, second) = (*packet.first().ok_or(Bad::TooShort)?, *packet.get(1).ok_or(Bad::TooShort)?);
    if first >> 6 != 2 {
        return Err(Bad::Version);
    }
    let timestamp = u32::from_be_bytes(packet.get(4..8).ok_or(Bad::TooShort)?.try_into().map_err(|_| Bad::TooShort)?);
    let mut start = 12 + usize::from(first & 0x0f) * 4;
    if first & 0x10 != 0 {
        let words = packet.get(start + 2..start + 4).ok_or(Bad::Extension)?;
        let words = usize::from(u16::from_be_bytes(words.try_into().map_err(|_| Bad::Extension)?));
        start += 4 + words * 4;
    }
    let mut end = packet.len();
    if first & 0x20 != 0 {
        let padding = usize::from(*packet.last().ok_or(Bad::Padding)?);
        end = end.checked_sub(padding).filter(|_| padding > 0).ok_or(Bad::Padding)?;
    }
    let payload = packet.get(start..end).ok_or(Bad::TooShort)?;
    Ok(Rtp { payload_type: second & 0x7f, marker: second & 0x80 != 0, timestamp, payload })
}

/// Lengthens 32-bit timestamps into the 64-bit clock a line counts in: a
/// wrap is not a jump, and a packet that arrives late goes back a little.
#[derive(Debug, Default)]
pub(crate) struct Clock {
    last: Option<(u32, i64)>,
}

impl Clock {
    pub(crate) fn extend(&mut self, timestamp: u32) -> i64 {
        let next = match self.last {
            None => i64::from(timestamp),
            Some((last, long)) => {
                // The signed difference of two 32-bit clocks, as RFC 3550 appendix A.1 reads sequence numbers.
                let step = i64::from(timestamp.wrapping_sub(last).cast_signed());
                long.saturating_add(step)
            }
        };
        self.last = Some((timestamp, next));
        next
    }
}

/// How much sound a client may send ahead of real time: twice the time since
/// its first packet, and a second more at the start (a client that sends the
/// first 200 ms at once, as a browser's jitter buffer does). Beyond it a
/// packet is dropped and counted, so a client that sends a file at the pace
/// of the network cannot fill a speaker's queue or the line's budget for long.
#[derive(Debug)]
pub(crate) struct Cap {
    start: Option<(Instant, i64)>,
    clock_rate: u32,
}

/// Seconds of sound a client may be ahead at the start.
const HEAD_START: Duration = Duration::from_secs(1);

impl Cap {
    pub(crate) fn new(clock_rate: u32) -> Self {
        Self { start: None, clock_rate: clock_rate.max(1) }
    }

    /// Whether the packet dated `pts`, arriving at `now`, is within the cap.
    pub(crate) fn allows(&mut self, now: Instant, pts: i64) -> bool {
        let (since, first) = *self.start.get_or_insert((now, pts));
        let media = u128::from(u64::try_from(pts.saturating_sub(first).max(0)).unwrap_or(0)) * 1000
            / u128::from(self.clock_rate);
        let real = now.saturating_duration_since(since).as_millis();
        media <= real.saturating_mul(2).saturating_add(HEAD_START.as_millis())
    }
}

#[cfg(test)]
#[path = "talk_rtp_tests.rs"]
mod tests;
