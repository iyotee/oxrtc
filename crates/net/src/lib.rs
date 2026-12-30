//! What the camera clients and the servers share: the TCP connection to a
//! camera, which tries every address of its name in turn ([`connect`]), TLS
//! over it with a choice of verification ([`Tls`]), and for the servers the
//! certificate they serve ([`ServerTls`]), the proxies they trust and the
//! client address behind one ([`TrustedProxies`], [`client_address`], the
//! PROXY protocol), and how far inside a network an address is ([`Class`], the
//! scale of the HLS source's address policy, D238). None knows a protocol on top of it; the HTTP and RTSP
//! crates each speak theirs.
#![forbid(unsafe_code)]

mod addr_class;
mod connect;
/// Harnesses for the fuzz targets (`fuzz/`) and their stable property tests.
#[cfg(any(test, feature = "fuzzing"))]
#[doc(hidden)]
pub mod fuzzing;
mod listeners;
mod multicast;
mod pin;
pub mod proxy_protocol;
mod server_tls;
/// A certificate and a client for tests (the `testing` feature).
#[cfg(any(test, feature = "testing"))]
pub mod testing;
mod tls;
mod trusted;
mod udp;
mod udp_bind;
mod udp_error;
mod udp_stats;
pub mod ws;

pub use addr_class::{Class, classify, classify_name, is_this_host};
pub use connect::{connect, connect_addrs, resolve};
pub use listeners::{DEFAULT_MAX_LISTENERS, ListenerRegistry, ListenerSlot, MAX_LISTENERS};
pub use multicast::{
    HostInterface, Interface, MAX_INTERFACE_NAME, host_interfaces, route_source, select_v4, select_v6,
};
pub use server_tls::{
    Accept, MAX_CHAIN, MAX_PEM_BYTES, ServerStream, ServerTls, ServerTlsError, TlsAcceptor, pem_text,
};
pub use tls::{MAX_PEM_ROOTS, Tls, TlsStream, pem_roots};
pub use trusted::{
    Cidr, Forwarding, MAX_HOPS, MAX_TRUSTED_PROXIES, TrustedError, TrustedProxies, client_address, hop_address,
};
pub use udp::{
    DATAGRAM_BUFFER, DEFAULT_UDP_READ_BUFFER_KIB, Datagram, MAX_UDP_READ_BUFFER_KIB, Reuse, UdpError, UdpListener,
    UdpSpec, rcvbuf_is_short,
};
pub use udp_stats::{UdpCounters, UdpStats};
