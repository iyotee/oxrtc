//! Who may feed a listening transport-stream source: the first sender that
//! sends something that looks like the stream's format, until it has been
//! silent for [`RELEASE_AFTER`], and no more than a ceiling of datagrams a
//! second.
//!
//! MediaMTX 1.21.3 takes the datagrams of every sender that passes `?source=`
//! and interleaves them into one demuxer; a second encoder (or a stranger who
//! can reach the port) corrupts the stream and nothing says so. Here a second
//! sender is counted and ignored for as long as the first talks, and takes
//! over only once the first has gone quiet (an encoder restarted from another
//! source port is carried on).

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use oxrtc_rawfmt::Format;

/// How long the locked sender may be silent before another may take its place.
pub const RELEASE_AFTER: Duration = Duration::from_secs(2);

/// What became of one datagram.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Admit {
    /// It belongs to the stream.
    Take,
    /// Another sender holds the lock.
    Other,
    /// Nobody holds the lock and this is not the stream's format.
    NotTheFormat,
    /// Over the packets-a-second ceiling.
    Shed,
}

/// Counts of what the lock has turned away.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Turned {
    /// Datagrams of a sender other than the locked one.
    pub other_sender: u64,
    /// Datagrams that could not start a stream.
    pub not_the_format: u64,
    /// Datagrams over the ceiling.
    pub shed: u64,
    /// Times the lock was released and taken by another sender.
    pub takeovers: u64,
}

/// The lock on a source's sender.
#[derive(Debug)]
pub struct SenderLock {
    format: Format,
    locked: Option<(SocketAddr, Instant)>,
    ever_locked: bool,
    max_pps: u32,
    window: (Option<Instant>, u32),
    turned: Turned,
}

/// Whether `data` is whole transport-stream packets of one stride, each with
/// its sync byte: 188, 204 (a Reed-Solomon trailer) or 192 (a 4-byte header
/// ahead of each packet, M2TS).
pub fn is_ts_datagram(data: &[u8]) -> bool {
    [(188_usize, 0_usize), (204, 0), (192, 4)].into_iter().any(|(stride, offset)| {
        data.len() >= stride
            && data.len().is_multiple_of(stride)
            && data.iter().skip(offset).step_by(stride).all(|byte| *byte == 0x47)
    })
}

impl SenderLock {
    /// A lock for a source of `format` that sheds more than `max_pps`
    /// datagrams a second.
    pub fn new(format: Format, max_pps: u32) -> Self {
        Self { format, locked: None, ever_locked: false, max_pps, window: (None, 0), turned: Turned::default() }
    }

    /// What the lock has turned away.
    pub fn turned(&self) -> Turned {
        self.turned
    }

    /// The locked sender, if there is one.
    pub fn sender(&self) -> Option<SocketAddr> {
        self.locked.map(|(from, _)| from)
    }

    /// Whether a datagram can start a stream: whole transport-stream packets
    /// for MPEG-TS, anything for a bitstream (which has no mark to check).
    fn starts_a_stream(&self, data: &[u8]) -> bool {
        match self.format {
            Format::MpegTs { .. } => is_ts_datagram(data),
            _ => !data.is_empty(),
        }
    }

    /// Decides one datagram of `from` that arrived at `now`.
    pub fn admit(&mut self, now: Instant, from: SocketAddr, data: &[u8]) -> Admit {
        if self.over_ceiling(now) {
            self.turned.shed += 1;
            return Admit::Shed;
        }
        if let Some((holder, last)) = self.locked
            && now.saturating_duration_since(last) >= RELEASE_AFTER
            && from != holder
        {
            self.locked = None;
        }
        match self.locked {
            Some((holder, _)) if holder == from => {
                self.locked = Some((holder, now));
                Admit::Take
            }
            Some(_) => {
                self.turned.other_sender += 1;
                Admit::Other
            }
            None if self.starts_a_stream(data) => {
                if self.ever_locked {
                    self.turned.takeovers += 1;
                }
                self.ever_locked = true;
                self.locked = Some((from, now));
                Admit::Take
            }
            None => {
                self.turned.not_the_format += 1;
                Admit::NotTheFormat
            }
        }
    }

    fn over_ceiling(&mut self, now: Instant) -> bool {
        let start = match self.window.0 {
            Some(start) if now.saturating_duration_since(start) < Duration::from_secs(1) => start,
            _ => {
                self.window = (Some(now), 0);
                now
            }
        };
        self.window = (Some(start), self.window.1.saturating_add(1));
        self.window.1 > self.max_pps
    }
}

#[cfg(test)]
#[path = "sender_tests.rs"]
mod tests;
