//! What a connection knows about the peer it serves, whatever carried it.
//!
//! [`conn::serve`](crate::conn) reads and writes any stream (a TCP socket, what
//! TLS made of one, later a WebSocket or an HTTP tunnel), so the session code
//! never sees the socket: it sees a [`PeerInfo`]. The connection limits stay at
//! accept (D9); a wrapper of the socket adds nothing to them.

use std::net::SocketAddr;

/// What carried the connection to this server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Via {
    /// A plain TCP connection to the RTSP port.
    Tcp,
    /// A TLS connection (RTSPS).
    Tls,
    /// RTSP over a WebSocket.
    WebSocket,
    /// RTSP over the two HTTP connections of a QuickTime tunnel.
    HttpTunnel,
}

/// The peer of a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PeerInfo {
    /// The client: the peer address of the socket, or the one a trusted
    /// proxy's PROXY protocol header names (what every limit, log and
    /// `rtsp.local_auth` see).
    pub addr: SocketAddr,
    /// The address the client reached this server on.
    pub local_addr: SocketAddr,
    /// What carried the connection.
    pub via: Via,
    /// Whether the connection is encrypted end to end to the client (TLS, or
    /// a tunnel over TLS): the only ones that may carry a key.
    pub secure: bool,
}

impl PeerInfo {
    /// A client on a plain TCP connection.
    pub fn tcp(addr: SocketAddr, local_addr: SocketAddr) -> Self {
        Self { addr, local_addr, via: Via::Tcp, secure: false }
    }

    /// A client on a TLS connection.
    pub fn tls(addr: SocketAddr, local_addr: SocketAddr) -> Self {
        Self { addr, local_addr, via: Via::Tls, secure: true }
    }
}
