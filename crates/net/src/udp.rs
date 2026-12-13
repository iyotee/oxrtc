//! A listening UDP socket, for the sources that wait for a sender
//! (`udp://`, `rtp://`, a camera pushing MPEG-TS) and the datagrams of RTSP
//! over UDP.
//!
//! What MediaMTX 1.21.3 does (`internal/protocols/udp/listener.go`):
//! `?source=<ip>` drops the datagrams of any other sender, `?interface=` picks
//! the interface of an IPv4 group (`all` joins every one), zero-length
//! datagrams are skipped, and the read buffer is the operating system's
//! unless set. oxrtc does each of these and adds: IPv6 groups, the
//! source-specific membership for a `source`, an interface by address, the
//! granted receive buffer read back (and said when it is under the request),
//! a port not shared unless it is a group's, a buffer of 65536 bytes so that
//! Windows never answers `WSAEMSGSIZE`, counters, and a bind error that names
//! the port and the reason.
//!
//! Not shared means that no socket gets the same address and port. On Windows
//! it does not cover a listener on every address (`0.0.0.0`, `::`): a program
//! of the host that binds one of its addresses at that port is given the
//! datagrams sent there. Only `SO_EXCLUSIVEADDRUSE` refuses it, which would
//! take `unsafe`; MediaMTX 1.21.3 is the same (D71).
//!
//! A group's listener takes that group's datagrams alone: the socket is bound
//! to the group where the system allows it (`udp_bind.rs`). Windows does not,
//! keeps groups apart per socket itself, and lets a datagram sent straight to
//! the host at the group's port in as well: a `source` is what keeps it out.
//!
//! The listener never sends: it cannot be made an amplifier. It has no
//! authentication (UDP has none to give): a `source` is a filter on the
//! sender's address, which a sender on the same network can forge.

use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use socket2::{Domain, Protocol, SockAddr, Socket, Type};
use tokio::net::UdpSocket;

use crate::listeners::{ListenerRegistry, ListenerSlot};
use crate::multicast::{self, Interface};
use crate::udp_bind::bind_address;
pub use crate::udp_error::UdpError;
use crate::udp_error::{RecvError, bind_error, classify};
use crate::udp_stats::{UdpCounters, UdpStats};

/// The datagram buffer: the longest UDP payload there is (65507 bytes over
/// IPv4) fits with room, so a read never comes back cut or refused.
pub const DATAGRAM_BUFFER: usize = 65_536;

/// The receive buffer asked for unless `sources.udp_read_buffer_kib` says
/// otherwise, in KiB: 4 MiB holds about 1.6 s of a 20 Mbit/s stream, the time
/// a busy runtime may leave the socket unread.
pub const DEFAULT_UDP_READ_BUFFER_KIB: usize = 4096;

/// The most `sources.udp_read_buffer_kib` takes, in KiB: 256 MiB.
pub const MAX_UDP_READ_BUFFER_KIB: usize = 262_144;

/// Whether the port may be shared with another socket.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Reuse {
    /// Shared for a multicast group (`SO_REUSEADDR`: several listeners, in
    /// this process or another, take the same group and port), not shared for
    /// a unicast address: on Windows `SO_REUSEADDR` lets another process
    /// take over the port of a running listener.
    #[default]
    Auto,
    /// Never shared.
    Exclusive,
    /// Always shared.
    Shared,
}

/// What a listener is asked to be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UdpSpec {
    /// The address and port to listen on: a unicast address (0.0.0.0 and ::
    /// are the operator's deliberate choice of every interface), or a
    /// multicast group, which is joined.
    pub addr: SocketAddr,
    /// Only datagrams from this sender are taken, the others are counted and
    /// dropped. For an IPv4 group the membership is source-specific too.
    pub source: Option<IpAddr>,
    /// The interface of a group, or of an unspecified unicast address.
    pub interface: Interface,
    /// The receive buffer asked for in KiB; 0 leaves the system's.
    pub rcvbuf_kib: usize,
    /// Whether the port is shared.
    pub reuse: Reuse,
}

impl UdpSpec {
    /// A listener on `addr` with the default buffer and no filter.
    pub fn new(addr: SocketAddr) -> Self {
        Self {
            addr,
            source: None,
            interface: Interface::Default,
            rcvbuf_kib: DEFAULT_UDP_READ_BUFFER_KIB,
            reuse: Reuse::Auto,
        }
    }
}

/// A datagram taken: its payload (valid until the next read) and sender.
#[derive(Debug, Clone, Copy)]
pub struct Datagram<'a> {
    /// The payload, never empty.
    pub data: &'a [u8],
    /// Who sent it.
    pub from: SocketAddr,
}

/// A bound UDP socket with a sender filter and counters.
#[derive(Debug)]
pub struct UdpListener {
    // Dropped first: the port is free again when the slot is.
    socket: UdpSocket,
    _slot: Option<ListenerSlot>,
    buf: Box<[u8]>,
    source: Option<IpAddr>,
    counters: Arc<UdpCounters>,
    local: SocketAddr,
    joined: Vec<String>,
    group: Option<IpAddr>,
    rcvbuf_granted: Option<usize>,
}

fn domain(ip: IpAddr) -> Domain {
    if ip.is_ipv4() { Domain::IPV4 } else { Domain::IPV6 }
}

/// What a receive buffer holds for data out of what the system reports: Linux
/// reports twice what it holds (it doubles the value for its bookkeeping, and
/// caps the ask at `net.core.rmem_max` before doubling), the others report it.
fn rcvbuf_held(granted_bytes: usize) -> usize {
    held(granted_bytes, cfg!(target_os = "linux"))
}

fn held(granted_bytes: usize, doubled: bool) -> usize {
    if doubled { granted_bytes / 2 } else { granted_bytes }
}

/// Whether the system gave less than was asked: on Linux an ask of 4 MiB under
/// an `rmem_max` of 2 MiB reports 4 MiB (2 MiB doubled), the size of the ask,
/// and holds half of it.
pub fn rcvbuf_is_short(requested_kib: usize, granted_bytes: usize) -> bool {
    is_short(requested_kib, granted_bytes, cfg!(target_os = "linux"))
}

fn is_short(requested_kib: usize, granted_bytes: usize, doubled: bool) -> bool {
    requested_kib != 0 && held(granted_bytes, doubled) < requested_kib.saturating_mul(1024)
}

impl UdpListener {
    /// Binds a listener.
    pub async fn bind(spec: UdpSpec) -> Result<Self, UdpError> {
        Self::make(spec, None)
    }

    /// Binds a listener holding a slot of `registry`, given back with it.
    pub async fn bind_in(registry: &ListenerRegistry, spec: UdpSpec) -> Result<Self, UdpError> {
        let slot = registry.reserve()?;
        Self::make(spec, Some(slot))
    }

    fn make(spec: UdpSpec, slot: Option<ListenerSlot>) -> Result<Self, UdpError> {
        if spec.rcvbuf_kib > MAX_UDP_READ_BUFFER_KIB {
            return Err(UdpError::Invalid(format!("receive buffer: at most {MAX_UDP_READ_BUFFER_KIB} KiB")));
        }
        let source = spec.source.map(|ip| ip.to_canonical());
        if let Some(source) = source
            && source.is_ipv4() != spec.addr.ip().is_ipv4()
        {
            return Err(UdpError::Invalid("source and address are of different IP families".into()));
        }
        let group = spec.addr.ip().is_multicast();
        let port = spec.addr.port();
        let socket = Socket::new(domain(spec.addr.ip()), Type::DGRAM, Some(Protocol::UDP))
            .map_err(|e| UdpError::Bind { port, source: e })?;
        let setup = |e: io::Error| UdpError::Bind { port, source: e };
        if spec.addr.is_ipv6() {
            // One family per listener: predictable on every system.
            socket.set_only_v6(true).map_err(setup)?;
        }
        let shared = match spec.reuse {
            Reuse::Auto => group,
            Reuse::Exclusive => false,
            Reuse::Shared => true,
        };
        if shared {
            socket.set_reuse_address(true).map_err(setup)?;
        }
        if spec.rcvbuf_kib != 0 {
            // A refusal leaves the system's buffer: the granted size says so.
            if let Err(error) = socket.set_recv_buffer_size(spec.rcvbuf_kib.saturating_mul(1024)) {
                tracing::warn!(port, %error, "udp: the receive buffer could not be set");
            }
        }
        let target = bind_address(&spec)?;
        socket.bind(&SockAddr::from(target)).map_err(|e| bind_error(port, e))?;
        let joined = if group {
            let local_port = socket.local_addr().ok().and_then(|a| a.as_socket()).map_or(port, |a| a.port());
            let joined = multicast::join(&socket, spec.addr.ip(), local_port, source, &spec.interface)?;
            if source.is_some() && spec.addr.is_ipv6() {
                tracing::info!(
                    "udp: IPv6 has no source-specific membership here: the sender is filtered after the read"
                );
            }
            joined
        } else {
            Vec::new()
        };
        let rcvbuf_granted = socket.recv_buffer_size().ok();
        if let Some(granted) = rcvbuf_granted
            && rcvbuf_is_short(spec.rcvbuf_kib, granted)
        {
            tracing::warn!(
                port,
                asked_kib = spec.rcvbuf_kib,
                granted_kib = rcvbuf_held(granted) / 1024,
                "udp: the system granted a smaller receive buffer than asked (Linux caps it at net.core.rmem_max)"
            );
        }
        socket.set_nonblocking(true).map_err(setup)?;
        let socket = UdpSocket::from_std(socket.into()).map_err(setup)?;
        let local = socket.local_addr().map_err(setup)?;
        if target.ip().is_unspecified() && !group {
            tracing::info!(%local, "udp: listening on every interface of this host (the address written is unspecified)");
        } else {
            tracing::info!(%local, group, interfaces = ?joined, "udp: listening");
        }
        Ok(Self {
            socket,
            _slot: slot,
            buf: vec![0; DATAGRAM_BUFFER].into_boxed_slice(),
            source,
            counters: Arc::new(UdpCounters::default()),
            local,
            joined,
            group: group.then_some(spec.addr.ip()),
            rcvbuf_granted,
        })
    }

    /// Waits for the next datagram of the sender asked for: an empty one, a
    /// cut one and one from another sender are counted and left out.
    pub async fn recv(&mut self) -> Result<Datagram<'_>, UdpError> {
        let (n, from) = loop {
            let (n, from) = match self.socket.recv_from(&mut self.buf).await {
                Ok(got) => got,
                Err(error) => match classify(&error) {
                    RecvError::TooLong => {
                        self.counters.oversized();
                        continue;
                    }
                    RecvError::Transient => {
                        self.counters.error();
                        continue;
                    }
                    RecvError::Fatal => return Err(UdpError::Recv(error)),
                },
            };
            if self.source.is_some_and(|source| from.ip().to_canonical() != source) {
                self.counters.filtered();
                continue;
            }
            if n == 0 {
                self.counters.empty();
                continue;
            }
            if n >= self.buf.len() {
                self.counters.oversized();
                continue;
            }
            break (n, from);
        };
        // n is under the buffer's length, so the slice is there.
        let data = self.buf.get(..n).unwrap_or_default();
        self.counters.delivered(data.len());
        Ok(Datagram { data, from })
    }

    /// The address bound (with the port the system chose for port 0).
    pub fn local_addr(&self) -> SocketAddr {
        self.local
    }

    /// The interfaces a group was joined on (empty for a unicast listener).
    pub fn joined(&self) -> &[String] {
        &self.joined
    }

    /// The multicast group joined, if the address was one. Where the system
    /// cannot bind a group's own address (Windows) [`Self::local_addr`] is the
    /// unspecified address and this is the group.
    pub fn group(&self) -> Option<IpAddr> {
        self.group
    }

    /// The receive buffer the system granted, in bytes, where it says (Linux
    /// reports twice what it holds for data).
    pub fn granted_rcvbuf(&self) -> Option<usize> {
        self.rcvbuf_granted
    }

    /// The counters, shared: they go on counting while the listener is read.
    pub fn counters(&self) -> Arc<UdpCounters> {
        Arc::clone(&self.counters)
    }

    /// What the counters read now.
    pub fn stats(&self) -> UdpStats {
        self.counters.snapshot()
    }
}

#[cfg(test)]
#[path = "udp_tests.rs"]
mod tests;
