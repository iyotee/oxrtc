//! Which peers are proxies, and the client address behind one.
//!
//! A server behind a reverse proxy sees the proxy's address on every
//! connection, so its per-address limits, its logs and its consumer listing
//! all collapse onto one address (D9). `api.trusted_proxies` and
//! `rtsp.trusted_proxies` name the addresses whose word is taken about the
//! client behind them: [`TrustedProxies`] is that list, [`client_address`]
//! reads what such a proxy says in `X-Forwarded-For` (or `Forwarded`, or
//! `X-Real-IP`), and a peer that is not listed is never believed: its headers
//! are not even read.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// Most entries of a list of trusted proxies.
pub const MAX_TRUSTED_PROXIES: usize = 64;

/// Most hops of a forwarding header looked at, from the right. A chain longer
/// than this is longer than any proxy chain, and the work a header costs
/// stays bounded whatever its size.
pub const MAX_HOPS: usize = 32;

/// Longest entry of a list, in bytes (a full IPv6 network is 43).
const MAX_ENTRY_BYTES: usize = 64;

/// Why an entry of a list is refused. Never quotes the entry: the caller
/// names the key and the entry's place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrustedError {
    /// Not an address or a network.
    NotAnAddress,
    /// A prefix length that is not a number, or too long for the family.
    BadPrefix,
    /// More than [`MAX_TRUSTED_PROXIES`] entries.
    TooMany,
}

impl fmt::Display for TrustedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAnAddress => f.write_str("not an IP address or a network (192.168.1.5, 10.0.0.0/8, fd00::/8)"),
            Self::BadPrefix => f.write_str("the prefix length is not a number within the address's size"),
            Self::TooMany => write!(f, "more than {MAX_TRUSTED_PROXIES} entries"),
        }
    }
}

impl std::error::Error for TrustedError {}

/// An address range: a network address and a prefix length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cidr {
    network: IpAddr,
    prefix: u8,
}

fn mask_v4(address: Ipv4Addr, prefix: u8) -> Ipv4Addr {
    let mask = u32::MAX.checked_shl(u32::from(32 - prefix.min(32))).unwrap_or(0);
    Ipv4Addr::from(u32::from(address) & mask)
}

fn mask_v6(address: Ipv6Addr, prefix: u8) -> Ipv6Addr {
    let mask = u128::MAX.checked_shl(u32::from(128 - prefix.min(128))).unwrap_or(0);
    Ipv6Addr::from(u128::from(address) & mask)
}

impl Cidr {
    /// A network, its host bits cleared. An IPv4-mapped IPv6 network of 96 bits
    /// or more is the IPv4 network it names.
    pub fn new(address: IpAddr, prefix: u8) -> Result<Self, TrustedError> {
        match address {
            IpAddr::V4(v4) if prefix <= 32 => Ok(Self { network: IpAddr::V4(mask_v4(v4, prefix)), prefix }),
            IpAddr::V6(v6) if prefix <= 128 => {
                if let (Some(v4), true) = (v6.to_ipv4_mapped(), prefix >= 96) {
                    let prefix = prefix - 96;
                    return Ok(Self { network: IpAddr::V4(mask_v4(v4, prefix)), prefix });
                }
                Ok(Self { network: IpAddr::V6(mask_v6(v6, prefix)), prefix })
            }
            _ => Err(TrustedError::BadPrefix),
        }
    }

    /// `192.168.1.5`, `10.0.0.0/8`, `::1`, `fd00::/8`: an address alone is the
    /// network of that one address.
    pub fn parse(text: &str) -> Result<Self, TrustedError> {
        let text = text.trim();
        if text.is_empty() || text.len() > MAX_ENTRY_BYTES {
            return Err(TrustedError::NotAnAddress);
        }
        let (address, prefix) = match text.split_once('/') {
            Some((address, prefix)) => {
                if prefix.is_empty() || prefix.len() > 3 || !prefix.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(TrustedError::BadPrefix);
                }
                (address, Some(prefix.parse::<u8>().map_err(|_| TrustedError::BadPrefix)?))
            }
            None => (text, None),
        };
        let address: IpAddr = address.parse().map_err(|_| TrustedError::NotAnAddress)?;
        let full = if address.is_ipv4() { 32 } else { 128 };
        Self::new(address, prefix.unwrap_or(full))
    }

    /// Whether `ip` is in the network (an IPv4-mapped address counts as its
    /// IPv4 address).
    pub fn contains(&self, ip: IpAddr) -> bool {
        match (self.network, ip.to_canonical()) {
            (IpAddr::V4(network), IpAddr::V4(ip)) => mask_v4(ip, self.prefix) == network,
            (IpAddr::V6(network), IpAddr::V6(ip)) => mask_v6(ip, self.prefix) == network,
            _ => false,
        }
    }
}

impl fmt::Display for Cidr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.network, self.prefix)
    }
}

/// The addresses whose word is taken about the client behind them. Empty (the
/// default): nobody's.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrustedProxies(Vec<Cidr>);

impl TrustedProxies {
    /// A list read from its entries (`api.trusted_proxies`); the error is the
    /// place of the entry refused and why.
    pub fn parse<S: AsRef<str>>(entries: &[S]) -> Result<Self, (usize, TrustedError)> {
        if entries.len() > MAX_TRUSTED_PROXIES {
            return Err((MAX_TRUSTED_PROXIES, TrustedError::TooMany));
        }
        entries
            .iter()
            .enumerate()
            .map(|(i, entry)| Cidr::parse(entry.as_ref()).map_err(|e| (i, e)))
            .collect::<Result<Vec<_>, _>>()
            .map(Self)
    }

    /// Whether nobody is trusted.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// How many entries.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether `ip` is listed.
    pub fn contains(&self, ip: IpAddr) -> bool {
        self.0.iter().any(|cidr| cidr.contains(ip))
    }

    /// The entries.
    pub fn entries(&self) -> &[Cidr] {
        &self.0
    }
}

/// The headers a proxy sets about the client, as the request carries them
/// (every line of each header, in order).
#[derive(Debug, Clone, Copy, Default)]
pub struct Forwarding<'a> {
    /// `X-Forwarded-For`.
    pub forwarded_for: &'a [&'a str],
    /// `Forwarded` (RFC 7239).
    pub forwarded: &'a [&'a str],
    /// `X-Real-IP`.
    pub real_ip: Option<&'a str>,
}

/// An address as a forwarding header writes it: bare, with a port
/// (`203.0.113.7:4711`), in brackets (`[2001:db8::1]`, `[2001:db8::1]:4711`),
/// quoted (RFC 7239). Anything else (`unknown`, `_hidden`, junk) is `None`.
pub fn hop_address(hop: &str) -> Option<IpAddr> {
    let hop = hop.trim();
    let hop = hop.strip_prefix('"').and_then(|h| h.strip_suffix('"')).unwrap_or(hop).trim();
    if let Some(rest) = hop.strip_prefix('[') {
        let (inside, after) = rest.split_once(']')?;
        let fine = after.is_empty() || after.strip_prefix(':').is_some_and(valid_port);
        return if fine { inside.parse::<Ipv6Addr>().ok().map(IpAddr::V6) } else { None };
    }
    if let Ok(ip) = hop.parse::<IpAddr>() {
        return Some(ip);
    }
    let (address, port) = hop.rsplit_once(':')?;
    if valid_port(port) { address.parse::<Ipv4Addr>().ok().map(IpAddr::V4) } else { None }
}

fn valid_port(port: &str) -> bool {
    !port.is_empty() && port.len() <= 5 && port.bytes().all(|b| b.is_ascii_digit()) && port.parse::<u16>().is_ok()
}

/// The `for=` value of each element of `Forwarded` lines, from the right.
fn forwarded_hops<'a>(lines: &'a [&'a str]) -> impl Iterator<Item = &'a str> {
    lines.iter().rev().flat_map(|line| line.rsplit(',')).map(|element| {
        element
            .split(';')
            .find_map(|pair| {
                let (name, value) = pair.split_once('=')?;
                name.trim().eq_ignore_ascii_case("for").then_some(value.trim())
            })
            .unwrap_or("")
    })
}

/// The client behind `peer`.
///
/// `peer` not listed: `peer`, the headers unread. Listed: the right-most hop
/// of the chain that is not itself listed (a chain of proxies of the same
/// operator adds its own addresses, so the first one from the right that is
/// not listed is the first one nobody vouches for - what the client, or a
/// forger, wrote itself lies to its left and is never read). A hop that is
/// not an address ends the walk at the hop to its right: a proxy writes
/// addresses. Every hop listed: the left-most of them. The chain is read in
/// `X-Forwarded-For`, else `Forwarded`, else `X-Real-IP`; at most
/// [`MAX_HOPS`] hops from the right.
pub fn client_address(peer: IpAddr, trusted: &TrustedProxies, headers: Forwarding<'_>) -> IpAddr {
    if !trusted.contains(peer) {
        return peer;
    }
    let mut hops: Vec<&str> =
        headers.forwarded_for.iter().rev().flat_map(|line| line.rsplit(',')).take(MAX_HOPS).collect();
    if hops.is_empty() {
        hops = forwarded_hops(headers.forwarded).take(MAX_HOPS).collect();
    }
    if hops.is_empty() {
        hops.extend(headers.real_ip);
    }
    let mut current = peer;
    for hop in hops {
        match hop_address(hop) {
            None => return current,
            Some(ip) if trusted.contains(ip) => current = ip,
            Some(ip) => return ip,
        }
    }
    current
}

#[cfg(test)]
#[path = "trusted_tests.rs"]
mod tests;
