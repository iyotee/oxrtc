//! Why a UDP listener could not be made or read, and what a failed receive
//! means for the read loop.

use std::io;
use std::net::IpAddr;

/// Why a UDP listener could not be made or read. No message carries a source
/// URL (a camera's password lives there): only ports, addresses and names the
/// operator wrote for the listener itself.
#[derive(Debug, thiserror::Error)]
pub enum UdpError {
    /// The port is held by another socket.
    #[error("udp port {port} is already in use (another program or another listener holds it)")]
    InUse {
        /// The port.
        port: u16,
    },
    /// The system refused the port.
    #[error("udp port {port}: permission denied ({hint})")]
    Denied {
        /// The port.
        port: u16,
        /// The usual causes on this system.
        hint: &'static str,
    },
    /// The address is not one of this host's.
    #[error("udp address {addr} is not an address of this host")]
    NotLocal {
        /// The address.
        addr: IpAddr,
    },
    /// The limit `sources.max_listeners` is reached.
    #[error("at most {max} listening sources at once (sources.max_listeners)")]
    TooManyListeners {
        /// The limit.
        max: usize,
    },
    /// The spec contradicts itself.
    #[error("invalid udp listener: {0}")]
    Invalid(String),
    /// No interface has that name.
    #[error("no interface named {0}")]
    NoSuchInterface(String),
    /// The interface has no usable address of the family.
    #[error("interface {interface} has no {family}")]
    NoAddress {
        /// The interface asked for.
        interface: String,
        /// What it lacks.
        family: &'static str,
    },
    /// The system has no route to the group.
    #[error("no route to the multicast group {group}: name the interface")]
    NoRoute {
        /// The group.
        group: IpAddr,
    },
    /// The group could not be joined.
    #[error("joining {group} on {interface} failed: {source}")]
    Join {
        /// The group.
        group: IpAddr,
        /// The interface tried last.
        interface: String,
        /// The system's reason.
        source: io::Error,
    },
    /// Any other failure to make the socket.
    #[error("udp port {port}: {source}")]
    Bind {
        /// The port.
        port: u16,
        /// The system's reason.
        source: io::Error,
    },
    /// A receive failed for good.
    #[error("udp receive: {0}")]
    Recv(io::Error),
}

pub(crate) fn bind_error(port: u16, error: io::Error) -> UdpError {
    match error.kind() {
        io::ErrorKind::AddrInUse => UdpError::InUse { port },
        io::ErrorKind::AddrNotAvailable => {
            UdpError::Invalid(format!("the address of port {port} is not an address of this host"))
        }
        io::ErrorKind::PermissionDenied => UdpError::Denied {
            port,
            hint: if cfg!(windows) {
                "a range Windows reserves (netsh interface ipv4 show excludedportrange protocol=udp, os error 10013) or a port another program holds exclusively"
            } else {
                "ports under 1024 need a privilege on this system"
            },
        },
        _ => UdpError::Bind { port, source: error },
    }
}

/// What the read loop does after a receive failed.
pub(crate) enum RecvError {
    TooLong,
    Transient,
    Fatal,
}

pub(crate) fn classify(error: &io::Error) -> RecvError {
    // WSAEMSGSIZE: Windows refuses a datagram longer than the buffer.
    if cfg!(windows) && error.raw_os_error() == Some(10040) {
        return RecvError::TooLong;
    }
    match error.kind() {
        // An ICMP error an earlier send raised, reported on the next read by
        // Windows; the listener never sends, but another path may.
        io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionRefused | io::ErrorKind::Interrupted => {
            RecvError::Transient
        }
        _ => RecvError::Fatal,
    }
}
