//! `captureHosts`: the machines a source made from a client's name may
//! connect to (plan 3.4, decision DE). A capture or `$MTX_PATH` in the host of
//! a source is refused when the file is read unless the entry says
//! `allowCaptureInHost: yes`; then the host the expansion names must be one of
//! these, and a loopback, link-local, unspecified or multicast address is
//! never one, whatever the list says (a client choosing `169.254.169.254` or
//! `127.0.0.1` is the request forgery this rule exists to stop).

use std::net::IpAddr;
use std::str::FromStr;

/// Longest list of hosts in one entry.
pub const MAX_CAPTURE_HOSTS: usize = 32;

/// Why a `captureHosts` item was refused. The text never holds the item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CaptureHostError {
    /// Empty, longer than 253 bytes, or a character no host name has.
    #[error("a capture host is a name, an address or an address with a prefix length")]
    Invalid,
    /// A prefix longer than the address.
    #[error("the prefix length of a capture host is out of range")]
    Prefix,
}

/// One item of `captureHosts`: a host name (matched whole, ASCII case
/// ignored), an address, or a network (`10.1.0.0/16`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureHost {
    /// A name such as `cams.lan`.
    Name(String),
    /// A network; a single address is a network of its full length.
    Net(IpAddr, u8),
}

impl CaptureHost {
    /// Reads one item.
    pub fn parse(text: &str) -> Result<Self, CaptureHostError> {
        let (host, prefix) = match text.split_once('/') {
            Some((host, prefix)) => (host, Some(prefix)),
            None => (text, None),
        };
        if let Ok(address) = IpAddr::from_str(host.trim_start_matches('[').trim_end_matches(']')) {
            let full = if address.is_ipv4() { 32 } else { 128 };
            let length = match prefix {
                None => full,
                Some(p) => p.parse::<u8>().map_err(|_| CaptureHostError::Invalid)?,
            };
            if length > full {
                return Err(CaptureHostError::Prefix);
            }
            return Ok(Self::Net(address, length));
        }
        let name_ok = prefix.is_none()
            && !host.is_empty()
            && host.len() <= 253
            && host.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'))
            && !host.starts_with(['.', '-'])
            && !host.ends_with('-');
        if name_ok { Ok(Self::Name(host.to_ascii_lowercase())) } else { Err(CaptureHostError::Invalid) }
    }
}

/// An address no capture may reach.
fn never(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(v4) => {
            v4.is_loopback() || v4.is_link_local() || v4.is_unspecified() || v4.is_multicast() || v4.is_broadcast()
        }
        IpAddr::V6(v6) => {
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || v6.segments().first().is_some_and(|s| s & 0xffc0 == 0xfe80)
                || v6.to_ipv4_mapped().is_some_and(|v4| never(IpAddr::V4(v4)))
        }
    }
}

fn contains(net: IpAddr, length: u8, address: IpAddr) -> bool {
    let bits = |ip: IpAddr| -> u128 {
        match ip {
            IpAddr::V4(v4) => u128::from(u32::from(v4)),
            IpAddr::V6(v6) => u128::from(v6),
        }
    };
    let (full, same) = match (net, address) {
        (IpAddr::V4(_), IpAddr::V4(_)) => (32u32, true),
        (IpAddr::V6(_), IpAddr::V6(_)) => (128u32, true),
        _ => (0, false),
    };
    if !same {
        return false;
    }
    let shift = full - u32::from(length);
    shift >= 128 || (bits(net) >> shift) == (bits(address) >> shift)
}

/// The list of an entry, parsed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CaptureHosts(Vec<CaptureHost>);

impl CaptureHosts {
    /// Reads the items; the first refused item is the error.
    pub fn parse(items: &[String]) -> Result<Self, CaptureHostError> {
        items.iter().map(|item| CaptureHost::parse(item)).collect::<Result<Vec<_>, _>>().map(Self)
    }

    /// Whether the list is empty.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether a source may connect to `host` (a name, an address, an address
    /// in brackets or with a `:port` already removed by the caller).
    pub fn allows(&self, host: &str) -> bool {
        let bare = host.trim_start_matches('[').trim_end_matches(']');
        if let Ok(address) = IpAddr::from_str(bare) {
            return !never(address)
                && self
                    .0
                    .iter()
                    .any(|item| matches!(item, CaptureHost::Net(net, length) if contains(*net, *length, address)));
        }
        let lower = bare.to_ascii_lowercase();
        self.0.iter().any(|item| matches!(item, CaptureHost::Name(name) if *name == lower))
    }
}
