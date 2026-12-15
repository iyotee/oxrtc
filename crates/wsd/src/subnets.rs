//! The addresses this host has and the subnets they sit on: what the
//! responder needs to choose an address a prober can reach (a device listed
//! on `192.168.1.10` is not announced to a peer on `10.0.0.0/24`) and to
//! drop a `Probe` whose source is not on any local subnet (the ordinary
//! spoofing guard for a protocol answered over UDP).

use std::net::IpAddr;

/// One address of this host, with its subnet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalAddr {
    /// The address.
    pub ip: IpAddr,
    /// The length of its subnet prefix.
    pub prefix: u8,
    /// The interface's name, for the log.
    pub interface: String,
    /// The interface's index (an IPv6 scope id), where the system gives one.
    pub index: Option<u32>,
}

impl LocalAddr {
    /// Whether `ip` is inside this address's subnet (same family only).
    pub fn contains(&self, ip: IpAddr) -> bool {
        match (self.ip, ip) {
            (IpAddr::V4(a), IpAddr::V4(b)) => {
                let bits = u32::from(self.prefix.min(32));
                let mask = if bits == 0 { 0 } else { u32::MAX << (32 - bits) };
                u32::from(a) & mask == u32::from(b) & mask
            }
            (IpAddr::V6(a), IpAddr::V6(b)) => {
                let bits = u32::from(self.prefix.min(128));
                let mask = if bits == 0 { 0 } else { u128::MAX << (128 - bits) };
                u128::from(a) & mask == u128::from(b) & mask
            }
            _ => false,
        }
    }
}

/// Whether a datagram from `source` can have come from a neighbour: its
/// address is on a subnet of one of `locals`, or it is this host's own
/// loopback (which no peer can forge onto a wire). A multicast, unspecified
/// or broadcast source is never legitimate.
pub fn is_local_source(locals: &[LocalAddr], source: IpAddr) -> bool {
    if source.is_multicast() || source.is_unspecified() {
        return false;
    }
    if let IpAddr::V4(v4) = source
        && v4.is_broadcast()
    {
        return false;
    }
    source.is_loopback() || locals.iter().any(|l| l.contains(source))
}

/// The addresses of this host's up, non-loopback interfaces. Empty when the
/// system cannot say (the responder then answers nobody: it has no address
/// to advertise either).
pub fn read_local_addresses() -> Vec<LocalAddr> {
    let Ok(all) = if_addrs::get_if_addrs() else { return Vec::new() };
    all.into_iter()
        .filter(|i| i.is_oper_up() && !i.is_loopback())
        .map(|i| {
            let (ip, prefix) = match &i.addr {
                if_addrs::IfAddr::V4(a) => (IpAddr::V4(a.ip), a.prefixlen),
                if_addrs::IfAddr::V6(a) => (IpAddr::V6(a.ip), a.prefixlen),
            };
            LocalAddr { ip, prefix, interface: i.name, index: i.index }
        })
        .collect()
}

#[cfg(test)]
#[path = "subnets_tests.rs"]
mod tests;
