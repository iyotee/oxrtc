//! The two sockets WS-Discovery needs. Receiving reuses
//! [`oxrtc_net::UdpListener`] unchanged ([`DiscoveryListener`]): it already
//! joins a multicast group on every up, non-loopback interface
//! (`Interface::All`) with the right `SO_REUSEADDR` handling, which is
//! exactly what port 3702 needs (it is shared with the host's own discovery
//! services: on Windows `dasHost.exe` already holds `0.0.0.0:3702` twice,
//! measured 2026-12-01; a bind without `SO_REUSEADDR` fails with os error
//! 10048, with it succeeds). Sending has no equivalent in `oxrtc-net` (its
//! own doc comment: "The listener never sends: it cannot be made an
//! amplifier"), so [`MulticastSender`] is this crate's own, small socket,
//! which picks the egress interface with `IP_MULTICAST_IF` the way a bound
//! local address alone does not guarantee on every system.

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6};

use oxrtc_net::{Interface, UdpError, UdpListener, UdpSpec, host_interfaces, route_source, select_v4, select_v6};
use socket2::{Domain, Protocol, SockAddr, Socket, Type};
use thiserror::Error;
use tokio::net::UdpSocket as TokioUdpSocket;

use crate::{WSD_GROUP_V4, WSD_GROUP_V6, WSD_PORT};

/// Why a discovery socket could not be made or found no interface to use.
#[derive(Debug, Error)]
pub enum DiscoverySocketError {
    /// Joining the WS-Discovery group failed (no address, no route, the
    /// system refused the join).
    #[error("the WS-Discovery group: {0}")]
    Listen(#[from] UdpError),
    /// No sender could be bound on any selected interface.
    #[error("no up, multicast-capable interface could be bound: {0}")]
    Sender(io::Error),
}

/// One datagram received on either the IPv4 or the IPv6 discovery group,
/// copied out of the listener's own buffer so the two can be read with one
/// `select!` without a lifetime tying them together.
#[derive(Debug, Clone)]
pub struct Received {
    /// The datagram's bytes.
    pub data: Vec<u8>,
    /// Who sent it.
    pub from: SocketAddr,
}

/// Listens for WS-Discovery datagrams (`ProbeMatches`, `Hello`, `Bye`) on
/// the IPv4 group (`239.255.255.250:3702`) and, where the host has one, the
/// IPv6 group (`[ff02::c]:3702`).
pub struct DiscoveryListener {
    v4: UdpListener,
    v6: Option<UdpListener>,
}

impl DiscoveryListener {
    /// Binds the group on `interface` (every up, non-loopback interface for
    /// [`Interface::All`], the default a [`crate::probe::ProbeSpec`] with no
    /// interface named uses). The IPv6 join is a bonus: a host with no IPv6
    /// multicast route (every proof on this programme's Hyper-V interfaces)
    /// still gets its IPv4 listener.
    pub async fn bind(interface: Interface) -> Result<Self, DiscoverySocketError> {
        let v4_addr = SocketAddr::V4(SocketAddrV4::new(WSD_GROUP_V4, WSD_PORT));
        let mut v4_spec = UdpSpec::new(v4_addr);
        v4_spec.interface = interface.clone();
        let v4 = UdpListener::bind(v4_spec).await.map_err(DiscoverySocketError::Listen)?;

        let v6_addr = SocketAddr::V6(SocketAddrV6::new(WSD_GROUP_V6, WSD_PORT, 0, 0));
        let mut v6_spec = UdpSpec::new(v6_addr);
        v6_spec.interface = interface;
        let v6 = UdpListener::bind(v6_spec).await.ok();

        Ok(Self { v4, v6 })
    }

    /// Waits for the next datagram on either group.
    pub async fn recv(&mut self) -> Result<Received, DiscoverySocketError> {
        let v6 = &mut self.v6;
        tokio::select! {
            r = self.v4.recv() => {
                let d = r.map_err(DiscoverySocketError::Listen)?;
                Ok(Received { data: d.data.to_vec(), from: d.from })
            }
            r = recv_optional(v6) => {
                let d = r.map_err(DiscoverySocketError::Listen)?;
                Ok(Received { data: d.data.to_vec(), from: d.from })
            }
        }
    }

    /// The IPv4 interfaces the group was actually joined on (the log's and
    /// the proofs' evidence that the right ones, and only those, were
    /// joined).
    pub fn joined(&self) -> &[String] {
        self.v4.joined()
    }
}

/// Reads from `listener` when it is `Some`, and never resolves when it is
/// `None`, so [`DiscoveryListener::recv`]'s `select!` can name both arms
/// unconditionally.
async fn recv_optional(listener: &mut Option<UdpListener>) -> Result<oxrtc_net::Datagram<'_>, UdpError> {
    match listener {
        Some(l) => l.recv().await,
        None => std::future::pending().await,
    }
}

/// The IPv4 addresses a [`crate::probe::Probe`] sends from for `interface`:
/// the same set [`oxrtc_net::select_v4`] would join a listener's group on,
/// so the probe leaves by every interface the responder (`OVD2`) or a
/// third-party one is heard on.
pub fn sending_addresses_v4(interface: &Interface) -> Result<Vec<Ipv4Addr>, DiscoverySocketError> {
    let table = host_interfaces().unwrap_or_default();
    let route = if matches!(interface, Interface::Default) {
        route_source(IpAddr::V4(WSD_GROUP_V4), WSD_PORT)
    } else {
        Err(io::Error::other("Interface::All and Interface::Name do not need the route"))
    };
    select_v4(&table, interface, route, WSD_GROUP_V4).map_err(DiscoverySocketError::Listen)
}

/// The IPv6 interface indexes a [`crate::probe::Probe`] sends from, mirror
/// of [`sending_addresses_v4`].
pub fn sending_interfaces_v6(interface: &Interface) -> Result<Vec<u32>, DiscoverySocketError> {
    let table = host_interfaces().unwrap_or_default();
    let route = if matches!(interface, Interface::Default) {
        route_source(IpAddr::V6(WSD_GROUP_V6), WSD_PORT)
    } else {
        Err(io::Error::other("Interface::All and Interface::Name do not need the route"))
    };
    select_v6(&table, interface, route).map_err(DiscoverySocketError::Listen)
}

/// A socket bound to one interface's own address, for sending a multicast
/// (or, once a responder exists, a unicast) WS-Discovery datagram from
/// exactly that interface and reading the unicast answers it draws.
pub struct MulticastSender {
    socket: TokioUdpSocket,
    interface: IpAddr,
}

fn sender_error(interface: IpAddr) -> impl Fn(io::Error) -> DiscoverySocketError {
    move |source| {
        tracing::debug!(%interface, %source, "wsd: a multicast sender could not be built on this interface");
        DiscoverySocketError::Sender(source)
    }
}

impl MulticastSender {
    /// A sender on `interface`'s own IPv4 address: bound to it so that
    /// replies are unicast back here, routed through it for multicast sends
    /// (`IP_MULTICAST_IF`, which a bound local address does not guarantee by
    /// itself on every system), `ttl` hops, and loopback delivery left on
    /// (`IP_MULTICAST_LOOP`) so a responder on this same host answers too.
    pub fn bind_v4(interface: Ipv4Addr, ttl: u32) -> Result<Self, DiscoverySocketError> {
        let err = sender_error(IpAddr::V4(interface));
        let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP)).map_err(&err)?;
        socket.bind(&SockAddr::from(SocketAddr::V4(SocketAddrV4::new(interface, 0)))).map_err(&err)?;
        socket.set_multicast_if_v4(&interface).map_err(&err)?;
        socket.set_multicast_ttl_v4(ttl).map_err(&err)?;
        socket.set_multicast_loop_v4(true).map_err(&err)?;
        socket.set_nonblocking(true).map_err(&err)?;
        let socket = TokioUdpSocket::from_std(socket.into()).map_err(&err)?;
        Ok(Self { socket, interface: IpAddr::V4(interface) })
    }

    /// A sender on the IPv6 interface of index `scope_id` (0 lets the
    /// system choose, as [`oxrtc_net::select_v6`]'s own default does).
    pub fn bind_v6(scope_id: u32, ttl: u32) -> Result<Self, DiscoverySocketError> {
        let err = sender_error(IpAddr::V6(Ipv6Addr::UNSPECIFIED));
        let socket = Socket::new(Domain::IPV6, Type::DGRAM, Some(Protocol::UDP)).map_err(&err)?;
        socket.set_only_v6(true).map_err(&err)?;
        socket
            .bind(&SockAddr::from(SocketAddr::V6(SocketAddrV6::new(Ipv6Addr::UNSPECIFIED, 0, 0, scope_id))))
            .map_err(&err)?;
        socket.set_multicast_if_v6(scope_id).map_err(&err)?;
        socket.set_multicast_hops_v6(ttl).map_err(&err)?;
        socket.set_multicast_loop_v6(true).map_err(&err)?;
        socket.set_nonblocking(true).map_err(&err)?;
        let socket = TokioUdpSocket::from_std(socket.into()).map_err(&err)?;
        Ok(Self { socket, interface: IpAddr::V6(Ipv6Addr::UNSPECIFIED) })
    }

    /// Sends `data` to `target`.
    pub async fn send_to(&self, data: &[u8], target: SocketAddr) -> io::Result<usize> {
        self.socket.send_to(data, target).await
    }

    /// Reads one datagram sent to this sender's own ephemeral port (where a
    /// well-behaved device unicasts its `ProbeMatches`).
    pub async fn recv(&self, buf: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
        self.socket.recv_from(buf).await
    }

    /// The interface this sender was bound on.
    pub fn interface(&self) -> IpAddr {
        self.interface
    }

    /// The address and ephemeral port this sender is reachable on.
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.socket.local_addr()
    }
}

#[cfg(test)]
#[path = "socket_tests.rs"]
mod tests;
