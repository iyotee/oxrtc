//! The candidates an answer advertises (host, ICE-TCP, server-reflexive,
//! relayed), the peer addresses an offer lists, and the local address a
//! datagram is said to have arrived on.

use std::borrow::Cow;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use str0m::Candidate;
use tracing::warn;

use crate::filters::Filters;

/// Most host candidates in one answer.
pub(crate) const MAX_CANDIDATES: usize = 16;
/// Most peer IPs read from one offer (each a TURN permission).
pub(crate) const MAX_OFFER_ADDRESSES: usize = 16;

/// Every local candidate of one answer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct LocalCandidates {
    /// UDP host candidates, on the shared socket.
    pub(crate) host: Vec<SocketAddr>,
    /// ICE-TCP passive candidates: each host address at the TCP port.
    pub(crate) tcp: Vec<SocketAddr>,
    /// Server-reflexive candidates: a STUN server's view of the shared
    /// socket, and the host candidate it stands for.
    pub(crate) reflexive: Vec<(SocketAddr, SocketAddr)>,
    /// Relayed candidates: TURN allocations.
    pub(crate) relayed: Vec<SocketAddr>,
}

impl LocalCandidates {
    /// `udp_port` is the shared socket's: a host address at it is an interface
    /// of this machine, whose TCP candidate is at `tcp_port`; a host address at
    /// another port is one the configuration named with its own (`webrtc.candidates`:
    /// a port a container or a router forwards), advertised for TCP at that same
    /// port as go2rtc does for both transports.
    pub(crate) fn gather(
        host: Vec<SocketAddr>,
        udp_port: u16,
        tcp_port: Option<u16>,
        mapped: &[SocketAddr],
        relayed: Vec<SocketAddr>,
    ) -> Self {
        let mut tcp: Vec<SocketAddr> = Vec::new();
        if let Some(port) = tcp_port {
            let at = |h: &SocketAddr| if h.port() == udp_port { SocketAddr::new(h.ip(), port) } else { *h };
            for addr in host.iter().map(at) {
                if !tcp.contains(&addr) {
                    tcp.push(addr);
                }
            }
        }
        let reflexive = mapped
            .iter()
            .filter(|m| !host.contains(m))
            .filter_map(|m| reflexive_base(&host, *m).map(|base| (*m, base)))
            .collect();
        Self { host, tcp, reflexive, relayed }
    }

    /// Keeps the host candidates of the network types `filters` lets through
    /// (`udp4`, `udp6`) and the ICE-TCP ones of its `tcp4` and `tcp6`: the
    /// written candidates included.
    pub(crate) fn networks(mut self, filters: &Filters) -> Self {
        self.host.retain(|a| filters.network(false, a.ip()));
        self.tcp.retain(|a| filters.network(true, a.ip()));
        self
    }

    /// Whether every candidate is a host one: ICE-lite then suffices (and
    /// str0m's ICE-lite refuses any other kind).
    pub(crate) fn host_only(&self) -> bool {
        self.reflexive.is_empty() && self.relayed.is_empty()
    }
}

/// The host candidate a mapped address stands for: the first of its family
/// that is not loopback (the one a packet to a STUN server leaves by, on
/// any machine with one route out).
fn reflexive_base(host: &[SocketAddr], mapped: SocketAddr) -> Option<SocketAddr> {
    let family = |h: &&SocketAddr| h.is_ipv4() == mapped.is_ipv4();
    host.iter().filter(family).find(|h| !h.ip().is_loopback()).or_else(|| host.iter().find(family)).copied()
}

/// A peer's SDP with each candidate line written the way str0m's SDP reader
/// takes it. It reads a candidate's extensions in one order only (`raddr`,
/// `tcptype`, `generation`, `network-id`, `ufrag`, `network-cost`) and
/// ignores the whole line otherwise, without a word: go2rtc 1.9.15 writes
/// `ufrag` before `generation`, so none of its candidates was ever dialled
/// and a pull connected only when go2rtc reached this server first
/// (`tests/pull_candidates.rs`). RFC 8839 allows any order. What ICE uses is
/// kept (the address, `raddr`, `rport`, `tcptype`, `ufrag`), the rest goes.
pub(crate) fn readable(sdp: &str) -> Cow<'_, str> {
    if !sdp.split('\n').any(|line| line.starts_with("a=candidate:")) {
        return Cow::Borrowed(sdp);
    }
    let mut out = String::with_capacity(sdp.len());
    for line in sdp.split_inclusive('\n') {
        if !line.starts_with("a=candidate:") {
            out.push_str(line);
            continue;
        }
        let text = line.trim_end_matches(['\r', '\n']);
        let mut words = text.split_ascii_whitespace();
        // foundation, component, transport, priority, address, port, "typ", type
        out.extend(words.by_ref().take(8).enumerate().flat_map(|(n, word)| [if n == 0 { "" } else { " " }, word]));
        let rest: Vec<&str> = words.collect();
        for name in ["raddr", "rport", "tcptype", "ufrag"] {
            let value = rest.as_chunks::<2>().0.iter().find(|[key, _]| *key == name);
            if let Some([_, value]) = value {
                out.extend([" ", name, " ", value]);
            }
        }
        out.push_str(line.get(text.len()..).unwrap_or_default());
    }
    Cow::Owned(out)
}

/// The IPs of the candidates an offer lists (a browser that waited for its
/// gathering lists its host, server-reflexive and relayed ones), at most
/// [`MAX_OFFER_ADDRESSES`]. A candidate str0m cannot read (an mDNS name) is
/// left out.
pub(crate) fn offer_addresses(sdp: &str) -> Vec<IpAddr> {
    let mut ips = Vec::new();
    for line in sdp.lines() {
        let Some(attribute) = line.trim().strip_prefix("a=") else { continue };
        if !attribute.starts_with("candidate:") {
            continue;
        }
        let Ok(candidate) = Candidate::from_sdp_string(attribute) else { continue };
        let ip = candidate.addr().ip();
        if !ips.contains(&ip) {
            ips.push(ip);
            if ips.len() == MAX_OFFER_ADDRESSES {
                break;
            }
        }
    }
    ips
}

/// The host candidates for a socket bound to `bound`: the bound address
/// itself when it is a specific IP; every interface address of the same
/// family (loopback last) when it is a wildcard, as `filters` take them
/// (`interfaces`, `ips`) and advertise them (`candidates`, `loopback`); then
/// the configured extras, which those two never remove. IPv4 comes first,
/// duplicates are removed, at most [`MAX_CANDIDATES`]. `filters.networks` is
/// [`LocalCandidates::networks`]'s.
pub(crate) fn host_candidates(bound: SocketAddr, extra: &[String], filters: &Filters) -> Vec<SocketAddr> {
    let mut found = Vec::new();
    if bound.ip().is_unspecified() {
        let mut interfaces: Vec<(String, IpAddr)> = match if_addrs::get_if_addrs() {
            Ok(list) => list.into_iter().map(|i| (i.name.clone(), i.ip())).collect(),
            Err(error) => {
                warn!(%error, "cannot list the network interfaces; advertising loopback only");
                Vec::new()
            }
        };
        interfaces.retain(|(name, ip)| {
            ip.is_ipv4() == bound.is_ipv4() && usable(*ip) && !ip.is_loopback() && filters.takes(name, *ip)
        });
        found.extend(interfaces.into_iter().map(|(_, ip)| SocketAddr::new(ip, bound.port())));
        let loopback = if bound.is_ipv4() { IpAddr::V4(Ipv4Addr::LOCALHOST) } else { IpAddr::V6(Ipv6Addr::LOCALHOST) };
        found.push(SocketAddr::new(loopback, bound.port()));
    } else {
        found.push(bound);
    }
    found.retain(|a| filters.advertises(a.ip()));
    for raw in extra {
        match parse_extra(raw, bound.port()) {
            Some(addr) if usable(addr.ip()) => found.push(addr),
            _ => warn!(candidate = %raw.chars().take(64).collect::<String>(), "ignoring an unusable candidate"),
        }
    }
    let mut unique: Vec<SocketAddr> = Vec::with_capacity(found.len());
    for addr in found {
        if !unique.contains(&addr) {
            unique.push(addr);
        }
    }
    unique.sort_by_key(|a| a.is_ipv6());
    unique.truncate(MAX_CANDIDATES);
    unique
}

/// `ip` or `ip:port` (`[v6]:port` too).
fn parse_extra(raw: &str, port: u16) -> Option<SocketAddr> {
    let raw = raw.trim();
    if let Ok(addr) = raw.parse::<SocketAddr>() {
        return Some(addr);
    }
    raw.trim_start_matches('[').trim_end_matches(']').parse::<IpAddr>().ok().map(|ip| SocketAddr::new(ip, port))
}

/// What ICE accepts as a host candidate.
fn usable(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => !(v.is_unspecified() || v.is_link_local() || v.is_broadcast() || v.is_multicast()),
        IpAddr::V6(v) => !(v.is_unspecified() || v.is_multicast() || v.is_unicast_link_local()),
    }
}

/// The local address a datagram from `source` is taken to have arrived on.
///
/// A socket bound to a specific address knows it. A wildcard socket does not
/// (that needs `IP_PKTINFO`), and ICE drops a request that did not arrive on
/// one of its candidates: the datagram is then attributed to the loopback
/// candidate for a loopback peer, else to the first other candidate of the
/// peer's family on the socket's port. Replies leave by the OS's route, so the
/// attribution only has to name *a* candidate the peer can reach.
pub(crate) fn arrival_address(bound: SocketAddr, candidates: &[SocketAddr], source: SocketAddr) -> SocketAddr {
    if !bound.ip().is_unspecified() {
        return bound;
    }
    let same_family = |c: &&SocketAddr| c.is_ipv4() == source.is_ipv4() && c.port() == bound.port();
    let pick = if source.ip().is_loopback() {
        candidates.iter().filter(same_family).find(|c| c.ip().is_loopback())
    } else {
        candidates.iter().filter(same_family).find(|c| !c.ip().is_loopback())
    };
    pick.or_else(|| candidates.iter().find(same_family)).copied().unwrap_or(bound)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use str0m::change::SdpOffer;

    const HEAD: &str = "a=candidate:2171261037 1 udp 2130706431 192.168.1.213 26854 typ host";

    #[test]
    fn the_extensions_ice_uses_are_written_in_the_order_str0m_reads() {
        for (given, written) in [
            (" ufrag sMTj generation 0", " ufrag sMTj"),
            (" generation 0 ufrag sMTj network-id 1 network-cost 10", " ufrag sMTj"),
            (" tcptype passive ufrag sMTj generation 0", " tcptype passive ufrag sMTj"),
            (" raddr 10.0.0.1 rport 9 x-new 1 ufrag a", " raddr 10.0.0.1 rport 9 ufrag a"),
            (" generation", ""),
            ("", ""),
        ] {
            let sdp = format!("v=0\r\n{HEAD}{given}\r\na=end-of-candidates\r\n");
            assert_eq!(readable(&sdp), format!("v=0\r\n{HEAD}{written}\r\na=end-of-candidates\r\n"));
        }
        assert!(matches!(readable("v=0\r\ns=-\r\n"), Cow::Borrowed(_)));
    }

    /// The defect itself: str0m's SDP reader drops go2rtc's line as written.
    #[test]
    fn a_candidate_str0m_drops_is_read_once_rewritten() {
        let mut rtc = str0m::RtcConfig::new().build(std::time::Instant::now());
        let mut api = rtc.sdp_api();
        api.add_media(str0m::media::MediaKind::Video, str0m::media::Direction::RecvOnly, None, None, None);
        let (offer, _pending) = api.apply().unwrap();
        // The line written after the first media line, as go2rtc's answer has it.
        let sdp = offer.to_sdp_string().replacen("a=mid:", &format!("{HEAD} ufrag sMTj generation 0\r\na=mid:"), 1);
        let read = |sdp: &str| {
            format!("{:?}", SdpOffer::from_sdp_string(sdp).unwrap())
                .matches("Candidate(host=192.168.1.213:26854")
                .count()
        };
        assert_eq!(read(&sdp), 0, "str0m reads it itself now: this rewrite can go");
        assert!(read(&readable(&sdp)) > 0);
    }

    proptest! {
        #[test]
        fn any_text_is_rewritten_without_a_panic_and_only_candidate_lines_change(sdp in "(a=candidate:[ -~]{0,60}\r?\n|[ -~]{0,40}\r?\n){0,8}") {
            let out = readable(&sdp);
            let others = |s: &str| s.split_inclusive('\n').filter(|l| !l.starts_with("a=candidate:")).map(str::to_owned).collect::<Vec<_>>();
            prop_assert_eq!(others(&out), others(&sdp));
            prop_assert_eq!(out.matches('\n').count(), sdp.matches('\n').count());
            prop_assert_eq!(readable(&out).into_owned(), out.into_owned());
        }
    }

    fn addr(s: &str) -> SocketAddr {
        s.parse().unwrap()
    }

    #[test]
    fn specific_bind_advertises_itself_and_extras() {
        let list = host_candidates(
            addr("127.0.0.1:5000"),
            &["192.168.1.42".into(), "203.0.113.9:40000".into()],
            &Filters::default(),
        );
        assert_eq!(list, vec![addr("127.0.0.1:5000"), addr("192.168.1.42:5000"), addr("203.0.113.9:40000")]);
    }

    #[test]
    fn wildcard_bind_lists_interfaces_with_loopback() {
        let list = host_candidates(addr("0.0.0.0:5000"), &[], &Filters::default());
        assert!(list.contains(&addr("127.0.0.1:5000")));
        assert!(list.iter().all(|a| a.is_ipv4() && a.port() == 5000 && !a.ip().is_unspecified()));
    }

    #[test]
    fn ipv4_first_duplicates_and_junk_removed() {
        let extra: Vec<String> = ["[2001:db8::1]:7000", "10.0.0.1", "10.0.0.1", "nonsense", "0.0.0.0", "169.254.1.1"]
            .map(String::from)
            .into();
        let list = host_candidates(addr("127.0.0.1:5000"), &extra, &Filters::default());
        assert_eq!(list, vec![addr("127.0.0.1:5000"), addr("10.0.0.1:5000"), addr("[2001:db8::1]:7000")]);
    }

    #[test]
    fn candidate_count_is_bounded() {
        let extra: Vec<String> = (1..=40).map(|i| format!("10.0.0.{i}")).collect();
        assert_eq!(host_candidates(addr("127.0.0.1:5000"), &extra, &Filters::default()).len(), MAX_CANDIDATES);
    }

    #[test]
    fn filters_choose_what_a_wildcard_takes_and_advertises_and_never_touch_the_extras() {
        let wild = addr("0.0.0.0:5000");
        let extra = vec!["203.0.113.9:40000".to_owned()];
        // No interface by that name: nothing found, the loopback, the extra.
        let none = Filters { interfaces: Some(vec!["no-such-interface".into()]), ..Filters::default() };
        assert_eq!(host_candidates(wild, &extra, &none), vec![addr("127.0.0.1:5000"), addr("203.0.113.9:40000")]);
        // An empty list removes everything found - the loopback too - and keeps what is written.
        let empty = Filters { candidates: Some(Vec::new()), ..Filters::default() };
        assert_eq!(host_candidates(wild, &extra, &empty), vec![addr("203.0.113.9:40000")]);
        let no_loopback = Filters { loopback: Some(false), ..Filters::default() };
        assert!(!host_candidates(wild, &[], &no_loopback).contains(&addr("127.0.0.1:5000")));
        // A bound address is advertised unless a list leaves it out.
        let only = Filters { candidates: Some(vec!["10.1.1.1".parse().unwrap()]), ..Filters::default() };
        assert_eq!(host_candidates(addr("127.0.0.1:5000"), &[], &only), Vec::<SocketAddr>::new());
        // Networks hold the written ones too, UDP and TCP apart.
        use crate::filters::Network::{Tcp4, Udp6};
        let extra = vec!["10.0.0.1".to_owned(), "[2001:db8::1]:7000".to_owned()];
        let all = host_candidates(addr("[::1]:5000"), &extra, &Filters::default());
        let udp6 = LocalCandidates::gather(all.clone(), 5000, Some(8555), &[], Vec::new())
            .networks(&Filters { networks: Some(vec![Udp6]), ..Filters::default() });
        assert_eq!(udp6.host, vec![addr("[::1]:5000"), addr("[2001:db8::1]:7000")]);
        assert!(udp6.tcp.is_empty(), "no tcp6 or tcp4 asked");
        let tcp4 = LocalCandidates::gather(all, 5000, Some(8555), &[], Vec::new())
            .networks(&Filters { networks: Some(vec![Tcp4]), ..Filters::default() });
        assert!(tcp4.host.is_empty());
        assert_eq!(tcp4.tcp, vec![addr("10.0.0.1:8555")]);
    }

    #[test]
    fn local_candidates_add_tcp_reflexive_and_relayed() {
        let host = vec![addr("192.168.1.5:8555"), addr("127.0.0.1:8555")];
        let mapped = [addr("198.51.100.9:40001"), addr("192.168.1.5:8555")];
        let local = LocalCandidates::gather(host.clone(), 8555, Some(8555), &mapped, vec![addr("203.0.113.7:50000")]);
        assert_eq!(local.tcp, host, "every host address at the TCP port");
        // A mapping equal to a host candidate adds nothing (no NAT in between).
        assert_eq!(local.reflexive, vec![(addr("198.51.100.9:40001"), addr("192.168.1.5:8555"))]);
        assert!(!local.host_only());
        let plain = LocalCandidates::gather(host, 8555, None, &[], Vec::new());
        assert!(plain.host_only() && plain.tcp.is_empty());
    }

    #[test]
    fn a_configured_address_with_its_own_port_is_advertised_for_tcp_at_that_port() {
        // A container publishing 8555 on 46974 of its host: the browser must be
        // told 172.26.0.9:46974 for UDP and for TCP, not the container's port.
        let host = vec![addr("172.17.0.2:8555"), addr("127.0.0.1:8555"), addr("172.26.0.9:46974")];
        let local = LocalCandidates::gather(host, 8555, Some(8555), &[], Vec::new());
        assert_eq!(local.tcp, vec![addr("172.17.0.2:8555"), addr("127.0.0.1:8555"), addr("172.26.0.9:46974")]);
        // The TCP listener on another port than the UDP socket: interfaces follow it, a named port stays.
        let host = vec![addr("172.17.0.2:8555"), addr("172.26.0.9:46974")];
        let local = LocalCandidates::gather(host, 8555, Some(9000), &[], Vec::new());
        assert_eq!(local.tcp, vec![addr("172.17.0.2:9000"), addr("172.26.0.9:46974")]);
    }

    #[test]
    fn an_offers_candidate_addresses_are_read_and_bounded() {
        let sdp = [
            "v=0",
            "a=candidate:1 1 udp 2122260223 192.168.1.20 50000 typ host",
            "a=candidate:2 1 udp 1686052607 198.51.100.3 50001 typ srflx raddr 192.168.1.20 rport 50000",
            "a=candidate:3 1 udp 2122260223 0a1b2c3d-1234.local 50000 typ host",
            "a=candidate:4 1 tcp 1518280447 192.168.1.20 9 typ host tcptype active",
            "a=mid:0",
        ]
        .join("\r\n");
        let ips: Vec<IpAddr> = ["192.168.1.20", "198.51.100.3"].map(|ip| ip.parse().unwrap()).into();
        assert_eq!(offer_addresses(&sdp), ips);
        let many: String = (1..=40).map(|i| format!("a=candidate:{i} 1 udp 1 10.0.0.{i} 5000 typ host\r\n")).collect();
        assert_eq!(offer_addresses(&many).len(), MAX_OFFER_ADDRESSES);
    }

    #[test]
    fn arrival_address_attribution() {
        let cands = [addr("192.168.1.5:5000"), addr("127.0.0.1:5000"), addr("203.0.113.9:40000")];
        let wild = addr("0.0.0.0:5000");
        assert_eq!(arrival_address(wild, &cands, addr("127.0.0.1:9")), addr("127.0.0.1:5000"));
        assert_eq!(arrival_address(wild, &cands, addr("192.168.1.77:9")), addr("192.168.1.5:5000"));
        assert_eq!(arrival_address(addr("10.1.1.1:5000"), &cands, addr("8.8.8.8:9")), addr("10.1.1.1:5000"));
        assert_eq!(arrival_address(wild, &[], addr("8.8.8.8:9")), wild);
    }
}
