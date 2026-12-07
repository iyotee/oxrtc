//! The address a UDP listener's socket is bound to: what the spec names, a
//! group's own address where the system allows one, or the address of the
//! interface asked for when the spec's is unspecified. An IPv6 address of
//! link-local scope keeps (or is given) its scope id: Linux refuses it
//! without one.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV6};

use crate::multicast::{self, HostInterface, Interface};
use crate::udp::{UdpError, UdpSpec};

/// Whether an IPv6 address means nothing without an interface: link-local
/// unicast (`fe80::/10`), and a group of interface-local or link-local scope.
fn needs_scope(ip: Ipv6Addr) -> bool {
    let [first, ..] = ip.segments();
    if ip.is_multicast() { first & 0x000f <= 2 } else { first & 0xffc0 == 0xfe80 }
}

fn with_scope(ip: IpAddr, port: u16, scope: u32) -> SocketAddr {
    match ip {
        IpAddr::V6(v6) if needs_scope(v6) => SocketAddr::V6(SocketAddrV6::new(v6, port, 0, scope)),
        _ => SocketAddr::new(ip, port),
    }
}

/// Where the socket of `spec` is bound.
pub(crate) fn bind_address(spec: &UdpSpec) -> Result<SocketAddr, UdpError> {
    let table = || multicast::host_interfaces().unwrap_or_default();
    if spec.addr.ip().is_multicast() {
        return group_address(spec, cfg!(windows), table);
    }
    if !spec.addr.ip().is_unspecified() {
        if spec.interface != Interface::Default && spec.interface != Interface::All {
            tracing::warn!("udp: the interface is ignored: the address is not a group and not unspecified");
        }
        // The address as written, its scope id with it.
        return Ok(spec.addr);
    }
    narrowed(spec, &table())
}

/// A group's socket takes that group's datagrams alone when it is bound to the
/// group: Linux and the BSDs deliver to a socket bound to "any" every group any
/// socket of the host joined on that port, and plain datagrams besides. Windows
/// refuses to bind a group and keeps groups apart per socket by itself. An IPv6
/// group of link-local scope is bound with the one interface it is joined on;
/// joined on several, one bind cannot name them all and "any" is what is left.
fn group_address(
    spec: &UdpSpec,
    windows: bool,
    table: impl FnOnce() -> Vec<HostInterface>,
) -> Result<SocketAddr, UdpError> {
    let port = spec.addr.port();
    let any = |ip: IpAddr| match ip {
        IpAddr::V4(_) => SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), port),
        IpAddr::V6(_) => SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), port),
    };
    let ip = spec.addr.ip();
    if windows {
        return Ok(any(ip));
    }
    let IpAddr::V6(group) = ip else { return Ok(spec.addr) };
    if !needs_scope(group) {
        return Ok(spec.addr);
    }
    let route = if spec.interface == Interface::Default { multicast::route_source(ip, port) } else { Ok(ip) };
    match multicast::select_v6(&table(), &spec.interface, route)?.as_slice() {
        [index] if *index != 0 => Ok(with_scope(ip, port, *index)),
        _ => {
            tracing::info!(
                %group,
                "udp: a link-local group joined on no single interface: the socket also takes this port's other datagrams"
            );
            Ok(any(ip))
        }
    }
}

/// An unspecified unicast address narrowed to the interface asked for.
fn narrowed(spec: &UdpSpec, table: &[HostInterface]) -> Result<SocketAddr, UdpError> {
    let any = spec.addr.ip();
    let port = spec.addr.port();
    match &spec.interface {
        Interface::Default | Interface::All => Ok(spec.addr),
        Interface::Addr(want) => {
            if want.is_ipv4() != any.is_ipv4() {
                return Err(UdpError::Invalid("interface and address are of different IP families".into()));
            }
            match table.iter().find(|e| e.ip == *want) {
                Some(entry) => Ok(with_scope(entry.ip, port, entry.index.unwrap_or(0))),
                None => Err(UdpError::NotLocal { addr: *want }),
            }
        }
        Interface::Name(name) => {
            let mut matching =
                table.iter().filter(|e| e.ip.is_ipv4() == any.is_ipv4() && multicast::named(e, name)).peekable();
            if matching.peek().is_none() {
                return Err(if table.iter().any(|e| multicast::named(e, name)) {
                    let family = if any.is_ipv4() { "IPv4" } else { "IPv6" };
                    UdpError::NoAddress { interface: name.clone(), family }
                } else {
                    UdpError::NoSuchInterface(name.clone())
                });
            }
            // An address that stands on its own before a link-local one.
            let linked = |e: &&HostInterface| matches!(e.ip, IpAddr::V6(v6) if needs_scope(v6));
            let mut entries: Vec<&HostInterface> = matching.collect();
            entries.sort_by_key(linked);
            match entries.first() {
                Some(entry) => Ok(with_scope(entry.ip, port, entry.index.unwrap_or(0))),
                None => Err(UdpError::NoSuchInterface(name.clone())),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, index: u32, ip: &str) -> HostInterface {
        HostInterface {
            name: name.into(),
            alias: None,
            index: Some(index),
            ip: ip.parse().unwrap(),
            up: true,
            loopback: false,
        }
    }

    fn table() -> Vec<HostInterface> {
        vec![
            entry("eth0", 2, "fe80::1"),
            entry("eth0", 2, "fd00::2"),
            entry("eth0", 2, "192.168.1.5"),
            entry("wlan0", 3, "fe80::3"),
            entry("v4only", 4, "10.0.0.4"),
        ]
    }

    fn spec(addr: &str, interface: Interface) -> UdpSpec {
        UdpSpec { interface, ..UdpSpec::new(addr.parse().unwrap()) }
    }

    #[test]
    fn a_written_address_is_bound_as_it_is_with_its_scope() {
        let scoped = SocketAddr::V6(SocketAddrV6::new("fe80::1".parse().unwrap(), 5000, 0, 7));
        assert_eq!(bind_address(&UdpSpec::new(scoped)).unwrap(), scoped);
        let v4 = "192.0.2.1:5000".parse().unwrap();
        assert_eq!(bind_address(&UdpSpec::new(v4)).unwrap(), v4);
    }

    #[test]
    fn a_group_is_bound_to_itself_where_the_system_allows_it() {
        for group in ["239.1.2.3:5000", "[ff15::1]:5000", "[ff0e::1]:5000"] {
            let spec = spec(group, Interface::Default);
            assert_eq!(group_address(&spec, false, table).unwrap(), spec.addr, "{group}");
        }
    }

    #[test]
    fn windows_binds_any_for_a_group() {
        let v4 = group_address(&spec("239.1.2.3:5000", Interface::Default), true, table).unwrap();
        assert_eq!(v4, "0.0.0.0:5000".parse().unwrap());
        let v6 = group_address(&spec("[ff15::1]:5000", Interface::Default), true, table).unwrap();
        assert_eq!(v6, "[::]:5000".parse().unwrap());
    }

    #[test]
    fn a_link_local_group_is_bound_with_its_one_interface() {
        let one = spec("[ff12::1]:5000", Interface::Name("wlan0".into()));
        let bound = group_address(&one, false, table).unwrap();
        assert_eq!(bound, SocketAddr::V6(SocketAddrV6::new("ff12::1".parse().unwrap(), 5000, 0, 3)));
        let many = spec("[ff02::1:5]:5000", Interface::All);
        assert_eq!(group_address(&many, false, table).unwrap(), "[::]:5000".parse().unwrap());
        let unknown = spec("[ff12::1]:5000", Interface::Name("nope".into()));
        assert!(matches!(group_address(&unknown, false, table), Err(UdpError::NoSuchInterface(_))));
    }

    #[test]
    fn an_unspecified_address_is_narrowed_to_the_interface_asked_for() {
        let at = |addr: &str, interface| narrowed(&spec(addr, interface), &table());
        let any4 = "0.0.0.0:5000";
        assert_eq!(at(any4, Interface::Default).unwrap(), any4.parse().unwrap());
        assert_eq!(at(any4, Interface::All).unwrap(), any4.parse().unwrap());
        assert_eq!(at(any4, Interface::Name("ETH0".into())).unwrap(), "192.168.1.5:5000".parse().unwrap());
        let by_address = Interface::Addr("192.168.1.5".parse().unwrap());
        assert_eq!(at(any4, by_address).unwrap(), "192.168.1.5:5000".parse().unwrap());
        // IPv6 by name: the address that stands on its own comes first.
        assert_eq!(at("[::]:5000", Interface::Name("eth0".into())).unwrap(), "[fd00::2]:5000".parse().unwrap());
        // Only a link-local one: it takes the interface's index.
        let wlan = at("[::]:5000", Interface::Name("wlan0".into())).unwrap();
        assert_eq!(wlan, SocketAddr::V6(SocketAddrV6::new("fe80::3".parse().unwrap(), 5000, 0, 3)));
        let linked = at("[::]:5000", Interface::Addr("fe80::1".parse().unwrap())).unwrap();
        assert_eq!(linked, SocketAddr::V6(SocketAddrV6::new("fe80::1".parse().unwrap(), 5000, 0, 2)));
    }

    #[test]
    fn an_interface_that_cannot_narrow_is_refused_by_what_is_wrong() {
        let at = |addr: &str, interface| narrowed(&spec(addr, interface), &table()).unwrap_err();
        assert!(matches!(at("0.0.0.0:1", Interface::Name("nope".into())), UdpError::NoSuchInterface(_)));
        assert!(matches!(at("0.0.0.0:1", Interface::Name("wlan0".into())), UdpError::NoAddress { family: "IPv4", .. }));
        assert!(matches!(at("[::]:1", Interface::Name("v4only".into())), UdpError::NoAddress { family: "IPv6", .. }));
        let foreign = Interface::Addr("192.0.2.9".parse().unwrap());
        assert!(matches!(at("0.0.0.0:1", foreign), UdpError::NotLocal { .. }));
        let other = Interface::Addr("fd00::2".parse().unwrap());
        assert!(matches!(at("0.0.0.0:1", other), UdpError::Invalid(_)));
    }
}
