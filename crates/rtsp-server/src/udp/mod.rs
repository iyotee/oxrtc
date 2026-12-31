//! RTP over UDP for the readers of the RTSP server (`rtsp.udp_listen`).
//!
//! One pair of sockets serves every session, as MediaMTX's `rtpAddress` and
//! `rtcpAddress` do: the RTP socket on the port asked for, the RTCP socket on
//! the next one, so that a firewall or a container publishes two ports however
//! many readers there are. A session is told apart by where its client listens
//! (`table.rs`), never by a socket of its own.
//!
//! What goes out is sent by the session's own task (`send.rs`), paced, and
//! never waits for the network: a datagram the system will not take now is
//! dropped and counted. What comes in is read by one task per socket: the
//! reports and goodbyes of the clients the table knows (`rtcp.rs`), and
//! nothing else. A datagram from an address and port that no session listens
//! on costs one lookup and a count; a report is believed only when it is about
//! the SSRC this server chose for that client. Media is only ever sent to the
//! address of the client's TCP connection, never to one a header names.

mod inbound;
mod receive;
mod rtcp;
mod send;
mod table;

use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use oxrtc_core::{CancellationToken, Refusals};
use socket2::{Domain, Protocol, SockAddr, Socket, Type};
use tokio::net::UdpSocket;

pub(crate) use inbound::{Datagram, QUEUE as INBOUND_QUEUE, SenderInfo, TrackIn, Uplink, rtp_header};
pub(crate) use receive::{Reported, spawn_receiver_reports};
pub(crate) use rtcp::sender_report;
pub(crate) use send::{Destination, spawn_sender};
pub use table::ReceiverStats;
pub(crate) use table::{Refused, Registration, RtpTarget, Session};

/// Default `rtsp.udp_max_payload`: the largest datagram, 1500 less the IP and
/// UDP headers (MediaMTX's `udpMaxPayloadSize`).
pub const DEFAULT_MAX_DATAGRAM: usize = 1472;

/// Smallest `rtsp.udp_max_payload`: an RTP header and a payload of a few
/// samples.
pub const MIN_MAX_DATAGRAM: usize = 200;

/// Default `rtsp.udp_buffer_kib`.
pub const DEFAULT_BUFFER_KIB: usize = 512;

/// Largest `rtsp.udp_buffer_kib`.
pub const MAX_BUFFER_KIB: usize = 16 * 1024;

/// What a datagram read may hold: more than any packet this server expects
/// back, less than the system's maximum.
const READ_BUFFER: usize = 2048;

/// How many pairs of ports a bind on port 0 tries before it gives up.
const PAIR_ATTEMPTS: usize = 64;

/// Settings of the shared sockets.
#[derive(Debug, Clone)]
pub struct UdpSettings {
    /// Where the RTP socket listens; the RTCP socket takes the next port.
    /// Port 0 picks a free even port with its odd neighbour.
    pub listen: SocketAddr,
    /// Largest datagram sent, an RTP packet with its 12 bytes of header.
    pub max_datagram: usize,
    /// Send and receive buffer of each socket, in KiB; 0 leaves the system's.
    pub buffer_kib: usize,
}

impl UdpSettings {
    /// Settings with the defaults of the other fields.
    pub fn new(listen: SocketAddr) -> Self {
        Self { listen, max_datagram: DEFAULT_MAX_DATAGRAM, buffer_kib: DEFAULT_BUFFER_KIB }
    }
}

/// What the sockets did, since they were bound.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UdpStats {
    /// Datagrams read, both sockets.
    pub received: u64,
    /// Datagrams from an address and port no session listens on.
    pub strangers: u64,
    /// Datagrams of a known client that were no usable RTCP.
    pub malformed: u64,
    /// Datagrams on the RTP port from a known client (a hole punch).
    pub punches: u64,
    /// Receiver reports taken.
    pub reports: u64,
    /// Goodbyes taken.
    pub goodbyes: u64,
    /// Reports of a known client that were not about its stream.
    pub foreign: u64,
    /// RTP and RTCP datagrams sent.
    pub sent: u64,
    /// Bytes of those.
    pub sent_bytes: u64,
    /// Datagrams dropped because the system had no room for them.
    pub dropped_full: u64,
    /// Datagrams dropped for being larger than `rtsp.udp_max_payload`.
    pub dropped_big: u64,
    /// RTP datagrams of publishers, queued for their connections.
    pub published: u64,
    /// Datagrams of a publisher that were no RTP.
    pub published_malformed: u64,
    /// Datagrams of a publisher with another SSRC than its stream's.
    pub published_foreign: u64,
    /// Datagrams of a publisher dropped because its connection's queue was full.
    pub published_full: u64,
    /// Receiver reports sent to publishers.
    pub reports_sent: u64,
}

#[derive(Debug, Default)]
pub(crate) struct Counters {
    received: AtomicU64,
    strangers: AtomicU64,
    malformed: AtomicU64,
    punches: AtomicU64,
    reports: AtomicU64,
    goodbyes: AtomicU64,
    foreign: AtomicU64,
    pub(crate) sent: AtomicU64,
    pub(crate) sent_bytes: AtomicU64,
    pub(crate) dropped_full: AtomicU64,
    pub(crate) dropped_big: AtomicU64,
    published: AtomicU64,
    published_malformed: AtomicU64,
    published_foreign: AtomicU64,
    published_full: AtomicU64,
    pub(crate) reports_sent: AtomicU64,
}

impl Counters {
    fn snapshot(&self) -> UdpStats {
        let get = |c: &AtomicU64| c.load(Ordering::Relaxed);
        UdpStats {
            received: get(&self.received),
            strangers: get(&self.strangers),
            malformed: get(&self.malformed),
            punches: get(&self.punches),
            reports: get(&self.reports),
            goodbyes: get(&self.goodbyes),
            foreign: get(&self.foreign),
            sent: get(&self.sent),
            sent_bytes: get(&self.sent_bytes),
            dropped_full: get(&self.dropped_full),
            dropped_big: get(&self.dropped_big),
            published: get(&self.published),
            published_malformed: get(&self.published_malformed),
            published_foreign: get(&self.published_foreign),
            published_full: get(&self.published_full),
            reports_sent: get(&self.reports_sent),
        }
    }
}

/// The shared pair of sockets and the table of the clients that use it.
pub(crate) struct Mux {
    rtp: Arc<UdpSocket>,
    rtcp: Arc<UdpSocket>,
    ports: (u16, u16),
    v6: bool,
    max_datagram: usize,
    table: Arc<table::Table>,
    counters: Arc<Counters>,
    unknown: Refusals,
}

impl std::fmt::Debug for Mux {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Mux").field("ports", &self.ports).field("registered", &self.table.len()).finish()
    }
}

fn bind_socket(addr: SocketAddr, buffer_kib: usize) -> io::Result<UdpSocket> {
    let domain = if addr.is_ipv4() { Domain::IPV4 } else { Domain::IPV6 };
    let socket = Socket::new(domain, Type::DGRAM, Some(Protocol::UDP))?;
    if addr.is_ipv6() {
        // `[::]` serves IPv4 clients too, as the TCP listener does.
        socket.set_only_v6(false)?;
    }
    if buffer_kib != 0 {
        let bytes = buffer_kib.saturating_mul(1024);
        for result in [socket.set_recv_buffer_size(bytes), socket.set_send_buffer_size(bytes)] {
            if let Err(error) = result {
                tracing::warn!(%error, "rtsp: the UDP socket buffer could not be set");
            }
        }
    }
    socket.bind(&SockAddr::from(addr))?;
    socket.set_nonblocking(true)?;
    UdpSocket::from_std(socket.into())
}

/// Binds the RTP socket on `listen` and the RTCP one on the next port.
fn bind_pair(settings: &UdpSettings) -> io::Result<(UdpSocket, UdpSocket)> {
    let at = |port: u16| SocketAddr::new(settings.listen.ip(), port);
    let next = |port: u16| {
        port.checked_add(1).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "the RTCP port, one past the RTP port, does not exist")
        })
    };
    if settings.listen.port() != 0 {
        let rtp = bind_socket(settings.listen, settings.buffer_kib)?;
        let rtcp = bind_socket(at(next(settings.listen.port())?), settings.buffer_kib)?;
        return Ok((rtp, rtcp));
    }
    let mut last = io::Error::new(io::ErrorKind::AddrInUse, "no free even and odd pair of ports");
    for _ in 0..PAIR_ATTEMPTS {
        let rtp = bind_socket(at(0), settings.buffer_kib)?;
        let port = rtp.local_addr()?.port();
        if port % 2 == 1 {
            continue;
        }
        match next(port).and_then(|odd| bind_socket(at(odd), settings.buffer_kib)) {
            Ok(rtcp) => return Ok((rtp, rtcp)),
            Err(error) => last = error,
        }
    }
    Err(last)
}

impl Mux {
    /// Binds the pair. Needs a running Tokio runtime.
    pub(crate) fn bind(settings: &UdpSettings) -> io::Result<Self> {
        let (rtp, rtcp) = bind_pair(settings)?;
        let ports = (rtp.local_addr()?.port(), rtcp.local_addr()?.port());
        tracing::info!(rtp = ports.0, rtcp = ports.1, "rtsp: UDP sockets bound");
        Ok(Self {
            rtp: Arc::new(rtp),
            rtcp: Arc::new(rtcp),
            ports,
            v6: settings.listen.is_ipv6(),
            max_datagram: settings.max_datagram.clamp(MIN_MAX_DATAGRAM, DEFAULT_MAX_DATAGRAM),
            table: Arc::new(table::Table::default()),
            counters: Arc::new(Counters::default()),
            unknown: Refusals::new(),
        })
    }

    /// The RTP and RTCP ports a client is told (`server_port=`).
    pub(crate) fn ports(&self) -> (u16, u16) {
        self.ports
    }

    /// Whether a client at `ip` can be sent to: an IPv4 client of an IPv6
    /// socket is served through its mapped address, an IPv6 one of an IPv4
    /// socket is not.
    pub(crate) fn serves(&self, ip: IpAddr) -> bool {
        self.v6 || ip.to_canonical().is_ipv4()
    }

    pub(crate) fn max_datagram(&self) -> usize {
        self.max_datagram
    }

    pub(crate) fn stats(&self) -> UdpStats {
        self.counters.snapshot()
    }

    /// Registers a track of `session` sent with `ssrc` to the client at `ip`
    /// whose ports are `ports`.
    pub(crate) fn register(
        &self,
        ip: IpAddr,
        ports: (u16, u16),
        ssrc: u32,
        session: &Arc<Session>,
    ) -> Result<Registration, Refused> {
        self.table.register(ip.to_canonical(), ports, ssrc, session)
    }

    /// Registers a track of a publisher at `ip` that sends from `ports`;
    /// `track` takes its datagrams, `None` drops them.
    pub(crate) fn register_publisher(
        &self,
        ip: IpAddr,
        ports: (u16, u16),
        track: Option<Arc<TrackIn>>,
    ) -> Result<Registration, Refused> {
        self.table.register_publisher(ip.to_canonical(), ports, track)
    }

    /// Tracks registered.
    #[cfg(test)]
    pub(crate) fn registered(&self) -> usize {
        self.table.len()
    }

    /// Reads both sockets until `cancel` fires.
    pub(crate) async fn run(self: Arc<Self>, cancel: CancellationToken) {
        tokio::join!(self.read(self.rtp.clone(), false, &cancel), self.read(self.rtcp.clone(), true, &cancel));
    }

    async fn read(&self, socket: Arc<UdpSocket>, rtcp: bool, cancel: &CancellationToken) {
        let mut buffer = vec![0u8; READ_BUFFER];
        let mut failures = 0u32;
        loop {
            let got = tokio::select! {
                biased;
                () = cancel.cancelled() => return,
                got = socket.recv_from(&mut buffer) => got,
            };
            match got {
                Ok((n, from)) => {
                    failures = 0;
                    self.counters.received.fetch_add(1, Ordering::Relaxed);
                    self.take(from, buffer.get(..n).unwrap_or_default(), rtcp);
                }
                // A datagram larger than the buffer (`WSAEMSGSIZE`), or
                // Windows telling the sender of an earlier datagram that its
                // port was closed (`WSAECONNRESET`): neither is this socket's
                // failure.
                Err(error) => {
                    failures = failures.saturating_add(1);
                    if failures > 16 {
                        tracing::debug!(%error, rtcp, "rtsp: UDP read keeps failing");
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                }
            }
        }
    }

    fn take(&self, from: SocketAddr, data: &[u8], rtcp: bool) {
        let ip = from.ip().to_canonical();
        if rtcp {
            if !self.table.knows_rtcp(ip, from.port()) {
                return self.stranger(from);
            }
            let packets = rtcp::parse(data);
            if packets.is_empty() {
                self.counters.malformed.fetch_add(1, Ordering::Relaxed);
                return;
            }
            let counter = match self.table.take_rtcp(ip, from.port(), &packets) {
                table::Taken::Report => &self.counters.reports,
                table::Taken::Goodbye => &self.counters.goodbyes,
                table::Taken::Foreign | table::Taken::Stranger => &self.counters.foreign,
            };
            counter.fetch_add(1, Ordering::Relaxed);
        } else {
            match self.table.rtp_target(ip, from.port()) {
                // What a reader sends to the RTP port is a hole punch for its
                // NAT (go2rtc, gortsplib), never media: read and let go.
                Some(RtpTarget::Punch) => {
                    self.counters.punches.fetch_add(1, Ordering::Relaxed);
                }
                // A datagram that filled the buffer was cut by the system:
                // what is left of it is no packet.
                Some(RtpTarget::Media(_)) if data.len() >= READ_BUFFER => {
                    self.counters.published_malformed.fetch_add(1, Ordering::Relaxed);
                }
                Some(RtpTarget::Media(track)) => {
                    let counter = match track.rtp(data, std::time::Instant::now()) {
                        inbound::Taking::Queued => &self.counters.published,
                        inbound::Taking::Malformed => &self.counters.published_malformed,
                        inbound::Taking::Foreign => &self.counters.published_foreign,
                        inbound::Taking::Full => &self.counters.published_full,
                    };
                    counter.fetch_add(1, Ordering::Relaxed);
                }
                Some(RtpTarget::Ignored) => {}
                None => self.stranger(from),
            }
        }
    }

    fn stranger(&self, from: SocketAddr) {
        self.counters.strangers.fetch_add(1, Ordering::Relaxed);
        if let Some(count) = self.unknown.refused() {
            tracing::debug!(%from, count, "rtsp: UDP datagrams from addresses no session listens on, dropped");
        }
    }
}

#[cfg(test)]
#[path = "mux_tests.rs"]
mod tests;

/// What the fuzz harness reaches (`fuzzing_udp.rs`).
#[cfg(any(test, feature = "fuzzing"))]
pub(crate) mod fuzzing {
    pub(crate) use super::inbound::{Taking, TrackIn, Uplink, rtp_header};
    pub(crate) use super::rtcp::{Packet, parse as parse_rtcp};
    pub(crate) use super::send::packets;
    pub(crate) use super::table::{Session, Table, Taken};
}
