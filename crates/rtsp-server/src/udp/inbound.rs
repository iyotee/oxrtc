//! The media a publisher sends over UDP (`RECORD` with `client_port=`).
//!
//! The shared sockets' read tasks hand each datagram of a registered
//! publisher to its [`TrackIn`], which does what has to be done at the
//! instant of arrival and nothing more: checks it is RTP, holds the stream to
//! the SSRC of its first packet, counts it for the receiver report, and
//! queues it for the publisher's connection task, which reorders, depacketizes
//! and publishes. The queue is bounded and never waited on: a publisher
//! faster than its connection can follow loses packets, counted, and never
//! stalls the sockets that every other session shares.
//!
//! A datagram is believed only from the address of the publisher's TCP
//! connection and the port it announced (the table's key), and only with the
//! SSRC of the first one accepted: a host that cannot see the stream cannot
//! guess the SSRC, so it cannot add to the publication.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use bytes::Bytes;
use oxrtc_core::CancellationToken;
use oxrtc_depacketize::Reception;
use tokio::sync::mpsc;

use super::rtcp::Packet;
use super::table::Taken;

/// Datagrams one publisher's connection may have waiting: about a second of
/// 1080p, and a bound on what a flood from the publisher's own address can
/// hold.
pub(crate) const QUEUE: usize = 1024;

/// One datagram, read at `at`.
#[derive(Debug)]
pub(crate) struct Datagram {
    /// The position of its track in the publication.
    pub(crate) track: usize,
    pub(crate) packet: Bytes,
    pub(crate) seq: u16,
    pub(crate) at: Instant,
}

/// What a publisher's tracks share: when it was last heard, and its goodbye.
#[derive(Debug)]
pub(crate) struct Uplink {
    epoch: Instant,
    /// Milliseconds after `epoch` of the last datagram taken; 0 for none yet.
    last_ms: AtomicU64,
    /// Tracks that have not said goodbye.
    live: AtomicUsize,
    /// Cancelled when the publisher has said goodbye over RTCP on every track.
    pub(crate) bye: CancellationToken,
}

impl Uplink {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self {
            epoch: Instant::now(),
            last_ms: AtomicU64::new(0),
            live: AtomicUsize::new(0),
            bye: CancellationToken::new(),
        })
    }

    fn heard(&self, at: Instant) {
        let ms = u64::try_from(at.saturating_duration_since(self.epoch).as_millis()).unwrap_or(u64::MAX).max(1);
        self.last_ms.fetch_max(ms, Ordering::AcqRel);
    }

    /// When a datagram was last taken, if one was.
    pub(crate) fn last_heard(&self) -> Option<Instant> {
        match self.last_ms.load(Ordering::Acquire) {
            0 => None,
            ms => self.epoch.checked_add(Duration::from_millis(ms)),
        }
    }
}

/// A publisher's sender report: its RTP time at an NTP time, read when it came.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SenderInfo {
    pub(crate) ntp_seconds: u32,
    pub(crate) ntp_fraction: u32,
    pub(crate) rtp: u32,
    pub(crate) at: Instant,
}

/// What became of an RTP datagram.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Taking {
    /// Queued for the connection.
    Queued,
    /// Not RTP.
    Malformed,
    /// An SSRC other than the one this track began with.
    Foreign,
    /// The queue was full.
    Full,
}

#[derive(Debug)]
struct State {
    /// The SSRC of the first packet taken.
    ssrc: Option<u32>,
    reception: Reception,
    sender: Option<SenderInfo>,
    /// A sender report that came before any media, and the SSRC it names:
    /// believed once the stream's first packet carries that SSRC.
    early: Option<(u32, SenderInfo)>,
    /// The stream said goodbye.
    gone: bool,
}

/// One track of a publication that arrives over UDP.
#[derive(Debug)]
pub(crate) struct TrackIn {
    uplink: Arc<Uplink>,
    track: usize,
    tx: mpsc::Sender<Datagram>,
    state: Mutex<State>,
}

/// The sequence number, timestamp and SSRC of an RTP packet; `None` for what
/// is no RTP header (version 2, the 12 fixed bytes).
pub(crate) fn rtp_header(data: &[u8]) -> Option<(u16, u32, u32)> {
    let head = data.get(..12)?;
    if head.first()? >> 6 != 2 {
        return None;
    }
    let word = |at: usize| Some(u32::from_be_bytes(head.get(at..at + 4)?.try_into().ok()?));
    let seq = u16::from_be_bytes([*head.get(2)?, *head.get(3)?]);
    Some((seq, word(4)?, word(8)?))
}

impl TrackIn {
    pub(crate) fn new(
        uplink: Arc<Uplink>,
        track: usize,
        tx: mpsc::Sender<Datagram>,
        clock_rate: std::num::NonZeroU32,
    ) -> Arc<Self> {
        uplink.live.fetch_add(1, Ordering::AcqRel);
        let state = State {
            ssrc: None,
            reception: Reception::new(clock_rate, Instant::now()),
            sender: None,
            early: None,
            gone: false,
        };
        Arc::new(Self { uplink, track, tx, state: Mutex::new(state) })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A datagram of the RTP socket, read at `at`.
    pub(crate) fn rtp(&self, data: &[u8], at: Instant) -> Taking {
        let Some((seq, timestamp, ssrc)) = rtp_header(data) else { return Taking::Malformed };
        let mut state = self.state();
        match state.ssrc {
            Some(locked) if locked != ssrc => return Taking::Foreign,
            _ => {}
        }
        let datagram = Datagram { track: self.track, packet: Bytes::copy_from_slice(data), seq, at };
        if self.tx.try_send(datagram).is_err() {
            return Taking::Full;
        }
        // Locked by the first packet that was taken, not by one that was only seen.
        if state.ssrc.replace(ssrc).is_none()
            && let Some((early_ssrc, info)) = state.early.take()
            && early_ssrc == ssrc
        {
            state.sender = Some(info);
            state.reception.sender_report_ntp(info.ntp_seconds, info.ntp_fraction, info.at);
        }
        state.reception.packet(seq, timestamp, at);
        drop(state);
        self.uplink.heard(at);
        Taking::Queued
    }

    /// A datagram of the RTCP socket, already read: a sender report dates the
    /// stream and feeds the last-SR field of the next receiver report; a
    /// goodbye is the stream's SSRC's, and when every track of the
    /// publication has said it, the publication ends.
    pub(crate) fn rtcp(&self, packets: &[Packet], at: Instant) -> Taken {
        let mut taken = Taken::Foreign;
        let mut state = self.state();
        for packet in packets {
            match packet {
                // FFmpeg sends its first report before its first packet.
                Packet::Sender { ssrc, ntp_seconds, ntp_fraction, rtp } if state.ssrc.is_none() => {
                    let info = SenderInfo { ntp_seconds: *ntp_seconds, ntp_fraction: *ntp_fraction, rtp: *rtp, at };
                    state.early = Some((*ssrc, info));
                }
                Packet::Sender { ssrc, ntp_seconds, ntp_fraction, rtp } if state.ssrc == Some(*ssrc) => {
                    state.sender =
                        Some(SenderInfo { ntp_seconds: *ntp_seconds, ntp_fraction: *ntp_fraction, rtp: *rtp, at });
                    state.reception.sender_report_ntp(*ntp_seconds, *ntp_fraction, at);
                    taken = Taken::Report;
                }
                Packet::Bye { sources } if state.ssrc.is_some_and(|ssrc| sources.contains(&ssrc)) => {
                    if !std::mem::replace(&mut state.gone, true) && self.uplink.live.fetch_sub(1, Ordering::AcqRel) == 1
                    {
                        self.uplink.bye.cancel();
                    }
                    taken = Taken::Goodbye;
                }
                _ => {}
            }
        }
        drop(state);
        if taken == Taken::Report {
            self.uplink.heard(at);
        }
        taken
    }

    /// The SSRC the publisher sends this track with and the block of the
    /// next receiver report about it; `None` before its first packet.
    pub(crate) fn report(&self, now: Instant) -> Option<(u32, oxrtc_depacketize::reception::Block)> {
        let mut state = self.state();
        let ssrc = state.ssrc?;
        Some((ssrc, state.reception.block(now)))
    }

    /// The last sender report of the stream, if one came.
    pub(crate) fn sender(&self) -> Option<SenderInfo> {
        self.state().sender
    }

    /// What the reception counted: packets received and expected.
    pub(crate) fn counts(&self) -> (u32, u32) {
        let state = self.state();
        (state.reception.received(), state.reception.expected())
    }
}

/// A track that was never registered, or whose session is over, is not one
/// the others wait for.
impl Drop for TrackIn {
    fn drop(&mut self) {
        if !self.state().gone {
            self.uplink.live.fetch_sub(1, Ordering::AcqRel);
        }
    }
}

#[cfg(test)]
#[path = "inbound_tests.rs"]
mod tests;
