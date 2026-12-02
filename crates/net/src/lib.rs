//! What the camera clients and the servers share: the TCP connection to a
//! camera, which tries every address of its name in turn ([`connect`]), TLS
//! over it with a choice of verification ([`Tls`]), and for the servers the
//! certificate they serve ([`ServerTls`]), the proxies they trust and the
//! client address behind one ([`TrustedProxies`], [`client_address`], the
//! PROXY protocol). None knows a protocol on top of it; the HTTP and RTSP
//! crates each speak theirs.
#![forbid(unsafe_code)]

mod connect;
/// Harnesses for the fuzz targets (`fuzz/`) and their stable property tests.
#[cfg(any(test, feature = "fuzzing"))]
#[doc(hidden)]
pub mod fuzzing;
mod pin;
pub mod proxy_protocol;
mod server_tls;
/// A certificate and a client for tests (the `testing` feature).
#[cfg(any(test, feature = "testing"))]
pub mod testing;
mod tls;
mod trusted;

pub use connect::connect;
pub use server_tls::{
    Accept, MAX_CHAIN, MAX_PEM_BYTES, ServerStream, ServerTls, ServerTlsError, TlsAcceptor, pem_text,
};
pub use tls::{Tls, TlsStream};
pub use trusted::{
    Cidr, Forwarding, MAX_HOPS, MAX_TRUSTED_PROXIES, TrustedError, TrustedProxies, client_address, hop_address,
};
