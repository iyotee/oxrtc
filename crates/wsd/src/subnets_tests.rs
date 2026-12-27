#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;

fn local(ip: &str, prefix: u8) -> LocalAddr {
    LocalAddr { ip: ip.parse().unwrap(), prefix, interface: "eth0".into(), index: Some(2) }
}

fn ip(text: &str) -> IpAddr {
    text.parse().unwrap()
}

#[test]
fn a_subnet_holds_its_own_neighbours_only() {
    let l = local("192.168.1.10", 24);
    assert!(l.contains(ip("192.168.1.200")));
    assert!(!l.contains(ip("192.168.2.1")));
    assert!(!l.contains(ip("10.0.0.1")));
    assert!(!l.contains(ip("fe80::1")), "another family is never inside");
}

#[test]
fn prefix_edges_are_exact() {
    assert!(local("10.0.0.1", 32).contains(ip("10.0.0.1")));
    assert!(!local("10.0.0.1", 32).contains(ip("10.0.0.2")));
    assert!(local("10.0.0.1", 0).contains(ip("203.0.113.9")));
    assert!(local("10.1.2.3", 8).contains(ip("10.200.0.1")));
    assert!(local("fe80::1", 64).contains(ip("fe80::abcd")));
    assert!(!local("fe80::1", 64).contains(ip("fe80:0:0:1::1")));
}

#[test]
fn a_source_off_every_local_subnet_is_not_local() {
    let locals = [local("192.168.1.10", 24), local("172.18.160.1", 20)];
    assert!(is_local_source(&locals, ip("192.168.1.77")));
    assert!(is_local_source(&locals, ip("172.18.170.2")));
    assert!(!is_local_source(&locals, ip("8.8.8.8")), "a spoofed public source is dropped");
    assert!(!is_local_source(&locals, ip("172.18.176.1")));
}

#[test]
fn loopback_is_local_and_the_impossible_sources_are_not() {
    assert!(is_local_source(&[], ip("127.0.0.1")));
    assert!(is_local_source(&[], ip("::1")));
    assert!(!is_local_source(&[local("0.0.0.0", 0)], ip("239.255.255.250")));
    assert!(!is_local_source(&[local("0.0.0.0", 0)], ip("0.0.0.0")));
    assert!(!is_local_source(&[local("0.0.0.0", 0)], ip("255.255.255.255")));
    assert!(!is_local_source(&[local("::", 0)], ip("ff02::c")));
}

#[test]
fn a_host_with_no_address_trusts_no_remote_source() {
    assert!(!is_local_source(&[], ip("192.168.1.77")));
}
