//! The sending side of a UDP reader: the packets of its frames, one datagram
//! each, spread over time, never waiting for the network.
//!
//! The packetizers write what TCP carries (`$`, a channel, a length, the
//! packet), so one packetizer serves both transports; this task cuts that
//! framing off and sends each packet to the client's port for its channel, the
//! RTP socket's for media and the RTCP socket's for reports. The queue in
//! front of it is the reader's [`Outbox`](crate::outbox::Outbox): bounded in
//! items and bytes, and a frame it refuses is dropped up to the next keyframe,
//! so a reader that cannot be sent to costs frames, never memory, and never
//! slows the hub or another reader (a reader is one task with its own queue).
//!
//! A keyframe is dozens of packets made at one instant. Sent at one instant
//! they overrun the receiver's socket buffer (Windows gives a socket 64 KiB)
//! and the picture is lost to the first gap; MediaMTX sends them so. The
//! [`Pacer`] lets a few go at once and the rest follow at a fixed rate.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use bytes::Bytes;
use tokio::net::UdpSocket;
use tokio::time::Instant;

use super::{Counters, Mux};
use crate::outbox::Inbox;

/// Datagrams of a frame that leave at once, before the pacing starts: 16
/// full packets, a small frame and the head of a large one.
pub(crate) const BURST_BYTES: usize = 24 * 1024;

/// The rate the rest of a large frame follows, bytes a second (100 Mbit/s: a
/// 300 KB keyframe takes 24 ms, a gap no picture rate minds and a socket
/// buffer of 64 KiB, which holds 5 ms of it, can keep up with).
pub(crate) const RATE_BYTES_PER_SECOND: usize = 12_500_000;

/// A wait shorter than this is not made: the timer would sleep longer.
const MIN_SLEEP: Duration = Duration::from_micros(400);

/// How long a datagram waits for room in the system's send buffer before it
/// is dropped.
const WRITABLE_WAIT: Duration = Duration::from_millis(5);

/// Where the packets of one track go.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Destination {
    /// The interleaved channel the packetizer writes the track's RTP on.
    pub(crate) rtp_channel: u8,
    /// And its sender reports.
    pub(crate) rtcp_channel: u8,
    /// The client's address: that of its RTSP connection.
    pub(crate) ip: IpAddr,
    /// The client's RTP and RTCP ports.
    pub(crate) ports: (u16, u16),
}

/// A token bucket: how long the next `bytes` must wait.
#[derive(Debug)]
pub(crate) struct Pacer {
    capacity: f64,
    rate: f64,
    tokens: f64,
    at: Instant,
}

impl Pacer {
    pub(crate) fn new(burst: usize, bytes_per_second: usize, now: Instant) -> Self {
        let capacity = burst as f64;
        Self { capacity, rate: (bytes_per_second as f64).max(1.0), tokens: capacity, at: now }
    }

    /// Takes `bytes` from the bucket at `now` and says how long to wait before
    /// sending them: nothing while the burst lasts, then the time the rate
    /// needs to pay back what was taken beyond it.
    pub(crate) fn charge(&mut self, bytes: usize, now: Instant) -> Duration {
        let elapsed = now.saturating_duration_since(self.at).as_secs_f64();
        self.at = now;
        self.tokens = (self.tokens + elapsed * self.rate).min(self.capacity) - bytes as f64;
        if self.tokens >= 0.0 { Duration::ZERO } else { Duration::from_secs_f64(-self.tokens / self.rate) }
    }
}

/// The packets of one queued item, as `(channel, packet)`; it stops at what
/// is no `$` frame (the packetizers write nothing else).
pub(crate) fn packets(item: &[u8]) -> impl Iterator<Item = (u8, &[u8])> {
    let mut rest = item;
    std::iter::from_fn(move || {
        let head = rest.get(..4)?;
        if head.first() != Some(&b'$') {
            return None;
        }
        let channel = *head.get(1)?;
        let length = usize::from(u16::from_be_bytes([*head.get(2)?, *head.get(3)?]));
        let packet = rest.get(4..4usize.checked_add(length)?)?;
        rest = rest.get(4 + length..)?;
        Some((channel, packet))
    })
}

/// The address to send to from a socket of the given family.
pub(super) fn target(v6_socket: bool, ip: IpAddr, port: u16) -> SocketAddr {
    match ip.to_canonical() {
        IpAddr::V4(v4) if v6_socket => SocketAddr::new(IpAddr::V6(v4.to_ipv6_mapped()), port),
        other => SocketAddr::new(other, port),
    }
}

struct Sender {
    rtp: Arc<UdpSocket>,
    rtcp: Arc<UdpSocket>,
    v6: bool,
    max_datagram: usize,
    counters: Arc<Counters>,
    destinations: Vec<Destination>,
    pacer: Pacer,
}

impl Sender {
    fn sent(&self, bytes: usize) {
        self.counters.sent.fetch_add(1, Ordering::Relaxed);
        self.counters.sent_bytes.fetch_add(bytes as u64, Ordering::Relaxed);
    }

    fn dropped(&self) {
        self.counters.dropped_full.fetch_add(1, Ordering::Relaxed);
    }

    async fn item(&mut self, item: &Bytes) {
        for (channel, packet) in packets(item) {
            let found = self.destinations.iter().find_map(|d| {
                if d.rtp_channel == channel {
                    Some((&self.rtp, target(self.v6, d.ip, d.ports.0)))
                } else if d.rtcp_channel == channel {
                    Some((&self.rtcp, target(self.v6, d.ip, d.ports.1)))
                } else {
                    None
                }
            });
            let Some((socket, to)) = found else { continue };
            if packet.len() > self.max_datagram {
                self.counters.dropped_big.fetch_add(1, Ordering::Relaxed);
                continue;
            }
            let wait = self.pacer.charge(packet.len(), Instant::now());
            if wait >= MIN_SLEEP {
                tokio::time::sleep(wait).await;
            }
            match socket.try_send_to(packet, to) {
                Ok(n) => self.sent(n),
                // Tokio knows a socket writable only after a turn of its
                // reactor, and a full buffer is the system's way to say that
                // it is behind: wait a moment for room, not for long.
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    let room = tokio::time::timeout(WRITABLE_WAIT, socket.writable()).await.is_ok();
                    match room.then(|| socket.try_send_to(packet, to)) {
                        Some(Ok(n)) => self.sent(n),
                        _ => self.dropped(),
                    }
                }
                // A refusal (ICMP on a closed port): the datagram is lost as
                // UDP may lose it.
                Err(_) => self.dropped(),
            }
        }
    }
}

/// Starts the task that sends what `inbox` receives, to `destinations`, until
/// the queue's sending half is dropped.
pub(crate) fn spawn_sender(mux: &Mux, mut inbox: Inbox, destinations: Vec<Destination>) {
    let mut sender = Sender {
        rtp: mux.rtp.clone(),
        rtcp: mux.rtcp.clone(),
        v6: mux.v6,
        max_datagram: mux.max_datagram,
        counters: mux.counters.clone(),
        destinations,
        pacer: Pacer::new(BURST_BYTES, RATE_BYTES_PER_SECOND, Instant::now()),
    };
    tokio::spawn(async move {
        while let Some(item) = inbox.next().await {
            sender.item(&item).await;
            inbox.release(item.len());
        }
    });
}

#[cfg(test)]
#[path = "send_tests.rs"]
mod tests;
