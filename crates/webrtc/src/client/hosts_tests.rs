//! The local side of a pulled session: which addresses it gathers host
//! candidates from, and the socket it binds (F29 WP3, D188).

use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use oxrtc_core::{AddressFilters, PeerConfig, PeerError};

use super::{bind, hosts};

fn with(filters: AddressFilters) -> PeerConfig {
    PeerConfig { address_filters: filters, ..PeerConfig::default() }
}

fn wildcard(port: u16) -> SocketAddr {
    SocketAddr::new(Ipv4Addr::UNSPECIFIED.into(), port)
}

fn ips(found: &[SocketAddr]) -> Vec<IpAddr> {
    found.iter().map(SocketAddr::ip).collect()
}

/// The UDP candidates of [`hosts`].
fn udp(bound: SocketAddr, config: &PeerConfig) -> Result<Vec<SocketAddr>, PeerError> {
    hosts(bound, config).map(|local| local.udp)
}

fn loopback() -> IpAddr {
    Ipv4Addr::LOCALHOST.into()
}

#[test]
fn loopback_is_gathered_only_when_the_signalling_host_is_loopback_or_the_key_says_so() {
    let off = udp(wildcard(4000), &PeerConfig::default());
    assert!(!ips(&off.unwrap_or_default()).contains(&loopback()), "never by default");
    let signalling = AddressFilters { allow_loopback: true, ..AddressFilters::default() };
    assert!(ips(&udp(wildcard(4000), &with(signalling)).unwrap()).contains(&loopback()));
    let never = AddressFilters { allow_loopback: true, loopback: Some(false), ..AddressFilters::default() };
    assert!(!ips(&udp(wildcard(4000), &with(never)).unwrap_or_default()).contains(&loopback()), "false is never");
    let always = AddressFilters { loopback: Some(true), ..AddressFilters::default() };
    assert!(ips(&udp(wildcard(4000), &with(always)).unwrap()).contains(&loopback()), "true is always");
}

#[test]
fn the_ips_and_the_interfaces_narrow_what_is_gathered() {
    let only = AddressFilters { loopback: Some(true), ips: vec![loopback()], ..AddressFilters::default() };
    assert_eq!(ips(&udp(wildcard(4000), &with(only)).unwrap()), vec![loopback()]);
    let elsewhere = AddressFilters {
        loopback: Some(true),
        ips: vec!["203.0.113.77".parse().unwrap()],
        ..AddressFilters::default()
    };
    let error = udp(wildcard(4000), &with(elsewhere)).unwrap_err();
    assert!(matches!(&error, PeerError::Unsupported(m) if m.contains("pull_ips")), "{error}");
    let nowhere = AddressFilters {
        interfaces: vec!["no-such-interface-0".to_owned()],
        loopback: Some(false),
        ..AddressFilters::default()
    };
    assert!(udp(wildcard(4000), &with(nowhere)).is_err(), "an interface that does not exist gives no address");
}

#[tokio::test]
async fn the_networks_choose_the_family_of_the_candidates_and_the_socket() {
    let udp6 = AddressFilters { networks: vec!["udp6".to_owned()], loopback: Some(true), ..AddressFilters::default() };
    assert!(udp(wildcard(4000), &with(udp6.clone())).is_err(), "no IPv6 address on an IPv4 socket");
    let tcp_only =
        AddressFilters { networks: vec!["tcp4".to_owned()], loopback: Some(true), ..AddressFilters::default() };
    let local = hosts(wildcard(4000), &with(tcp_only)).unwrap();
    assert!(local.udp.is_empty(), "ICE over TCP is not UDP");
    assert!(local.tcp.contains(&loopback()) && local.restricted, "{:?}", local.tcp);
    let udp_only = AddressFilters { networks: vec!["udp4".to_owned()], ..AddressFilters::default() };
    assert!(hosts(wildcard(4000), &with(udp_only)).unwrap().tcp.is_empty(), "no TCP connection leaves then");
    let udp4 = AddressFilters { networks: vec!["udp4".to_owned()], loopback: Some(true), ..AddressFilters::default() };
    assert!(udp(wildcard(4000), &with(udp4)).unwrap().iter().all(|a| a.is_ipv4()));
    // `udp6` alone binds on IPv6 (a machine with no IPv6 stack says so).
    match bind(&with(udp6)) {
        Ok((_, bound)) => assert!(bound.is_ipv6(), "{bound}"),
        Err(PeerError::Unreachable(_)) => {}
        Err(other) => panic!("{other}"),
    }
}

#[tokio::test]
async fn the_socket_comes_from_the_range_and_a_range_with_no_free_port_names_its_key() {
    // A range of three ports a probe found free just now.
    let free: Vec<u16> = {
        let probes: Vec<_> = (0..3).map(|_| std::net::UdpSocket::bind("0.0.0.0:0").unwrap()).collect();
        let mut ports: Vec<u16> = probes.iter().map(|s| s.local_addr().unwrap().port()).collect();
        ports.sort_unstable();
        ports
    };
    let (low, high) = (free[0], free[2]);
    let ranged = PeerConfig { udp_ports: Some((low, high)), ..PeerConfig::default() };
    // Whatever is free in [low, high] is taken: the port is inside the range.
    let (socket, bound) = bind(&ranged).unwrap();
    assert!((low..=high).contains(&bound.port()), "{bound} outside {low}-{high}");
    // Exhausted: every port of a one-port range is held.
    let held = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
    let port = held.local_addr().unwrap().port();
    let exhausted = PeerConfig { udp_ports: Some((port, port)), ..PeerConfig::default() };
    let error = bind(&exhausted).unwrap_err();
    assert!(matches!(&error, PeerError::Unreachable(m) if m.contains("webrtc.pull_udp_ports")), "{error}");
    drop(socket);
}
