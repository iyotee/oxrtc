//! Networks: `192.168.1.0/24`, `10.0.0.7`, `::1`, `fd00::/8`. The type behind
//! a user's `ips`, `auth.trusted_proxies` and every other list of addresses.
//!
//! An IPv4-mapped IPv6 address (`::ffff:192.168.1.5`, what a dual-stack
//! socket reports for an IPv4 peer) is the IPv4 address it maps, on both
//! sides of a comparison, so `192.168.1.0/24` covers the peer whichever way
//! the socket spelled it. Host bits written after a prefix are cleared
//! (`192.168.1.77/24` is `192.168.1.0/24`), as Go's `net.ParseCIDR` does for
//! the network it returns.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::str::FromStr;

/// Most networks in one list.
pub const MAX_NETWORKS: usize = 64;
/// Longest entry, in bytes (an IPv6 address with a prefix is 43).
pub const MAX_ENTRY_BYTES: usize = 45;

/// Why an entry is not a network. Never quotes the entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum IpNetError {
    /// An empty entry.
    #[error("an empty address")]
    Empty,
    /// More than 45 bytes.
    #[error("an address of more than {MAX_ENTRY_BYTES} bytes")]
    TooLong,
    /// Not an IPv4 or IPv6 address.
    #[error("not an IP address")]
    BadAddress,
    /// The part after `/` is not a number, or is above the address's width.
    #[error("not a valid prefix length")]
    BadPrefix,
}

/// One network: an address with its prefix length, host bits cleared.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct IpNet {
    addr: IpAddr,
    prefix: u8,
}

/// The canonical form of an address: a mapped IPv6 address is its IPv4.
fn canonical(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4),
        v4 => v4,
    }
}

fn mask_v4(addr: Ipv4Addr, prefix: u8) -> Ipv4Addr {
    let mask = u32::MAX.checked_shl(32 - u32::from(prefix)).unwrap_or(0);
    Ipv4Addr::from(u32::from(addr) & mask)
}

fn mask_v6(addr: Ipv6Addr, prefix: u8) -> Ipv6Addr {
    let mask = u128::MAX.checked_shl(128 - u32::from(prefix)).unwrap_or(0);
    Ipv6Addr::from(u128::from(addr) & mask)
}

impl IpNet {
    /// The network of `addr` with `prefix` bits (host bits cleared), or `None`
    /// when `prefix` is above the address's width. A mapped IPv6 address with
    /// a prefix of 96 or more is the IPv4 network it names.
    pub fn new(addr: IpAddr, prefix: u8) -> Option<Self> {
        match addr {
            IpAddr::V4(v4) if prefix <= 32 => Some(Self { addr: IpAddr::V4(mask_v4(v4, prefix)), prefix }),
            IpAddr::V6(v6) if prefix <= 128 => match v6.to_ipv4_mapped() {
                Some(v4) if prefix >= 96 => {
                    Some(Self { addr: IpAddr::V4(mask_v4(v4, prefix - 96)), prefix: prefix - 96 })
                }
                _ => Some(Self { addr: IpAddr::V6(mask_v6(v6, prefix)), prefix }),
            },
            _ => None,
        }
    }

    /// Exactly `addr`.
    pub fn host(addr: IpAddr) -> Self {
        let addr = canonical(addr);
        let prefix = if addr.is_ipv4() { 32 } else { 128 };
        Self { addr, prefix }
    }

    /// The network's first address.
    pub fn addr(&self) -> IpAddr {
        self.addr
    }

    /// The prefix length, in bits of the network's own family.
    pub fn prefix(&self) -> u8 {
        self.prefix
    }

    /// Whether `ip` is in the network.
    pub fn contains(&self, ip: IpAddr) -> bool {
        match (self.addr, canonical(ip)) {
            (IpAddr::V4(net), IpAddr::V4(ip)) => mask_v4(ip, self.prefix) == net,
            (IpAddr::V6(net), IpAddr::V6(ip)) => mask_v6(ip, self.prefix) == net,
            _ => false,
        }
    }
}

impl FromStr for IpNet {
    type Err = IpNetError;

    fn from_str(text: &str) -> Result<Self, IpNetError> {
        if text.is_empty() {
            return Err(IpNetError::Empty);
        }
        if text.len() > MAX_ENTRY_BYTES {
            return Err(IpNetError::TooLong);
        }
        let (address, prefix) = match text.split_once('/') {
            Some((address, prefix)) => (address, Some(prefix)),
            None => (text, None),
        };
        let addr: IpAddr = address.parse().map_err(|_| IpNetError::BadAddress)?;
        let Some(prefix) = prefix else { return Ok(Self::host(addr)) };
        // Digits only: no sign, no space, no leading plus, at most three.
        if prefix.is_empty() || prefix.len() > 3 || !prefix.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(IpNetError::BadPrefix);
        }
        let prefix: u8 = prefix.parse().map_err(|_| IpNetError::BadPrefix)?;
        Self::new(addr, prefix).ok_or(IpNetError::BadPrefix)
    }
}

impl fmt::Display for IpNet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.addr, self.prefix)
    }
}

/// Why a list is refused: which entry, and what is wrong with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum IpNetsError {
    /// More than 64 entries.
    #[error("more than {MAX_NETWORKS} networks")]
    TooMany,
    /// Entry number `index` (from 0) is refused.
    #[error("entry {index}: {error}")]
    Entry {
        /// Its place in the list.
        index: usize,
        /// What is wrong.
        error: IpNetError,
    },
}

/// A list of networks. Empty means "any address" where a user's `ips` is
/// read, and "none" where trusted proxies are: the caller picks with
/// [`IpNets::allows`] or [`IpNets::contains`].
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct IpNets(Vec<IpNet>);

impl IpNets {
    /// The list of the entries, at most 64, each at most 45 bytes.
    pub fn parse<'a>(entries: impl IntoIterator<Item = &'a str>) -> Result<Self, IpNetsError> {
        let mut list = Vec::new();
        for (index, entry) in entries.into_iter().enumerate() {
            if index >= MAX_NETWORKS {
                return Err(IpNetsError::TooMany);
            }
            list.push(entry.parse().map_err(|error| IpNetsError::Entry { index, error })?);
        }
        Ok(Self(list))
    }

    /// The networks.
    pub fn as_slice(&self) -> &[IpNet] {
        &self.0
    }

    /// No network was written.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether `ip` is in at least one network (an empty list contains nobody).
    pub fn contains(&self, ip: IpAddr) -> bool {
        self.0.iter().any(|net| net.contains(ip))
    }

    /// A user's `ips`: an empty list lets every address through.
    pub fn allows(&self, ip: IpAddr) -> bool {
        self.0.is_empty() || self.contains(ip)
    }
}
