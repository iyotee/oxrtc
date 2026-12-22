//! go2rtc's `webrtc.filters` (internal/webrtc/README.md, "Configuration
//! filters"): which of the addresses found on the machine are advertised, and
//! the ports a server with no port of its own binds in.
//!
//! - `candidates`: the host addresses to advertise, of those found; an empty
//!   list advertises none of them (the candidates one writes in
//!   `webrtc.candidates` are never filtered by it).
//! - `loopback`: whether 127.0.0.1 is advertised (here on by default, as a
//!   viewer on the same machine needs it; go2rtc's is off).
//! - `networks`: the network types advertised (`udp4`, `udp6`, `tcp4`, `tcp6`).
//! - `interfaces` and `ips`: where a wildcard `listen` looks for addresses.
//! - `udp_ports`: the range the UDP port is taken from when `listen` names
//!   none (go2rtc takes a random port of it for each connection, which one
//!   shared socket has no use for).

use std::net::IpAddr;

/// A network type of `filters.networks`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Network {
    /// `udp4`.
    Udp4,
    /// `udp6`.
    Udp6,
    /// `tcp4`.
    Tcp4,
    /// `tcp6`.
    Tcp6,
}

impl Network {
    /// `udp4`, `udp6`, `tcp4` or `tcp6`, in any case.
    pub fn parse(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "udp4" => Some(Self::Udp4),
            "udp6" => Some(Self::Udp6),
            "tcp4" => Some(Self::Tcp4),
            "tcp6" => Some(Self::Tcp6),
            _ => None,
        }
    }
}

/// `webrtc.filters`: each `None` filters nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Filters {
    /// The host addresses advertised among those found.
    pub candidates: Option<Vec<IpAddr>>,
    /// Whether the loopback address is advertised (`None`: it is).
    pub loopback: Option<bool>,
    /// The network types advertised.
    pub networks: Option<Vec<Network>>,
    /// The interfaces a wildcard `listen` takes addresses from, by name.
    pub interfaces: Option<Vec<String>>,
    /// The addresses a wildcard `listen` takes.
    pub ips: Option<Vec<IpAddr>>,
    /// The range of the UDP port when `listen` has none.
    pub udp_ports: Option<(u16, u16)>,
}

impl Filters {
    /// Whether an address found on interface `name` is taken by a wildcard
    /// `listen` (`interfaces` and `ips`).
    pub(crate) fn takes(&self, name: &str, ip: IpAddr) -> bool {
        self.interfaces.as_ref().is_none_or(|list| list.iter().any(|n| n == name))
            && self.ips.as_ref().is_none_or(|list| list.contains(&ip))
    }

    /// Whether a host address found (or bound) is advertised (`candidates`
    /// and `loopback`).
    pub(crate) fn advertises(&self, ip: IpAddr) -> bool {
        if ip.is_loopback() && self.loopback == Some(false) {
            return false;
        }
        self.candidates.as_ref().is_none_or(|list| list.contains(&ip))
    }

    /// Whether `networks` lets a candidate of this family and transport be advertised.
    pub(crate) fn network(&self, tcp: bool, ip: IpAddr) -> bool {
        let kind = match (tcp, ip.is_ipv4()) {
            (false, true) => Network::Udp4,
            (false, false) => Network::Udp6,
            (true, true) => Network::Tcp4,
            (true, false) => Network::Tcp6,
        };
        self.networks.as_ref().is_none_or(|list| list.contains(&kind))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[test]
    fn no_filter_takes_and_advertises_everything() {
        let filters = Filters::default();
        assert!(filters.takes("eth0", ip("192.168.1.5")) && filters.advertises(ip("127.0.0.1")));
        for tcp in [false, true] {
            assert!(filters.network(tcp, ip("10.0.0.1")) && filters.network(tcp, ip("2001:db8::1")));
        }
    }

    #[test]
    fn interfaces_and_ips_choose_what_a_wildcard_takes() {
        let by_name = Filters { interfaces: Some(vec!["eno1".into()]), ..Filters::default() };
        assert!(by_name.takes("eno1", ip("10.0.0.2")) && !by_name.takes("wlan0", ip("10.0.0.3")));
        let by_ip = Filters { ips: Some(vec![ip("192.168.1.123")]), ..Filters::default() };
        assert!(by_ip.takes("any", ip("192.168.1.123")) && !by_ip.takes("any", ip("192.168.1.124")));
        let both = Filters { interfaces: by_name.interfaces, ips: by_ip.ips, ..Filters::default() };
        assert!(!both.takes("eno1", ip("192.168.1.124")), "both must agree");
    }

    #[test]
    fn candidates_and_loopback_choose_what_is_advertised() {
        let some = Filters { candidates: Some(vec![ip("192.168.1.123")]), ..Filters::default() };
        assert!(some.advertises(ip("192.168.1.123")) && !some.advertises(ip("192.168.1.124")));
        assert!(!some.advertises(ip("127.0.0.1")), "a list names the loopback too");
        let none = Filters { candidates: Some(Vec::new()), ..Filters::default() };
        assert!(!none.advertises(ip("192.168.1.123")), "an empty list removes every address found");
        assert!(!Filters { loopback: Some(false), ..Filters::default() }.advertises(ip("127.0.0.1")));
        assert!(!Filters { loopback: Some(false), ..Filters::default() }.advertises(ip("::1")));
        assert!(Filters { loopback: Some(true), ..Filters::default() }.advertises(ip("127.0.0.1")));
    }

    #[test]
    fn networks_choose_the_family_and_the_transport() {
        let filters = Filters { networks: Some(vec![Network::Udp4, Network::Tcp6]), ..Filters::default() };
        assert!(filters.network(false, ip("10.0.0.1")) && !filters.network(true, ip("10.0.0.1")));
        assert!(!filters.network(false, ip("::1")) && filters.network(true, ip("::1")));
        for (name, parsed) in
            [("udp4", Network::Udp4), ("UDP6", Network::Udp6), ("Tcp4", Network::Tcp4), ("tcp6", Network::Tcp6)]
        {
            assert_eq!(Network::parse(name), Some(parsed));
        }
        assert_eq!(Network::parse("udp"), None);
    }
}
