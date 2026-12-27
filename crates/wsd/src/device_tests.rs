#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;

fn local(ip: &str, prefix: u8, name: &str) -> LocalAddr {
    LocalAddr { ip: ip.parse().unwrap(), prefix, interface: name.into(), index: Some(1) }
}

fn entry(listen: &str) -> DeviceEntry {
    DeviceEntry {
        endpoint: "urn:uuid:dev".into(),
        types: Vec::new(),
        scopes: Vec::new(),
        listen: listen.parse().unwrap(),
        port: 8080,
        path: "/onvif/device_service".into(),
        tls: false,
    }
}

fn host() -> Vec<LocalAddr> {
    vec![local("192.168.1.10", 24, "eth0"), local("172.18.160.1", 20, "vEthernet"), local("fe80::1", 64, "eth0")]
}

#[test]
fn a_device_with_no_types_is_a_network_video_transmitter() {
    let types: Vec<String> = entry("0.0.0.0").advertised_types().iter().map(DeviceType::text).collect();
    assert_eq!(types, ["dn:NetworkVideoTransmitter", "tds:Device"]);
}

#[test]
fn a_prober_is_told_only_the_address_it_can_reach() {
    let e = entry("0.0.0.0");
    assert_eq!(
        e.xaddrs_for_peer(&host(), "192.168.1.77".parse().unwrap()),
        ["http://192.168.1.10:8080/onvif/device_service"]
    );
    assert_eq!(
        e.xaddrs_for_peer(&host(), "172.18.170.5".parse().unwrap()),
        ["http://172.18.160.1:8080/onvif/device_service"]
    );
    assert!(
        e.xaddrs_for_peer(&host(), "10.9.9.9".parse().unwrap()).is_empty(),
        "no address on the prober's subnet: nothing to say"
    );
}

#[test]
fn a_prober_on_this_host_is_told_every_address() {
    let list = entry("0.0.0.0").xaddrs_for_peer(&host(), "127.0.0.1".parse().unwrap());
    assert_eq!(list.len(), 2);
}

#[test]
fn a_device_bound_to_one_address_lists_that_address_only() {
    let list = entry("192.168.1.10").xaddrs_for_peer(&host(), "172.18.170.5".parse().unwrap());
    assert!(list.is_empty());
    assert_eq!(entry("192.168.1.10").xaddrs_for_peer(&host(), "192.168.1.5".parse().unwrap()).len(), 1);
}

#[test]
fn a_device_bound_to_an_address_the_host_lacks_lists_nothing() {
    assert!(entry("203.0.113.5").xaddrs_for_peer(&host(), "203.0.113.9".parse().unwrap()).is_empty());
    assert!(entry("203.0.113.5").xaddrs_on(&host(), "eth0").is_empty());
}

#[test]
fn a_loopback_device_is_not_reachable_beyond_loopback() {
    assert!(!entry("127.0.0.1").is_reachable_beyond_loopback());
    assert!(entry("0.0.0.0").is_reachable_beyond_loopback());
    assert!(entry("192.168.1.10").is_reachable_beyond_loopback());
}

#[test]
fn a_multicast_message_lists_the_addresses_of_its_own_interface() {
    let e = entry("0.0.0.0");
    assert_eq!(e.xaddrs_on(&host(), "eth0"), ["http://192.168.1.10:8080/onvif/device_service"]);
    assert_eq!(e.xaddrs_on(&host(), "vEthernet"), ["http://172.18.160.1:8080/onvif/device_service"]);
    assert!(e.xaddrs_on(&host(), "wlan9").is_empty());
}

#[test]
fn an_ipv6_address_is_bracketed_and_a_link_local_one_is_never_listed() {
    let mut e = entry("::");
    e.tls = true;
    let locals = vec![local("fe80::1", 64, "eth0"), local("2001:db8::5", 64, "eth0")];
    assert_eq!(e.xaddrs_on(&locals, "eth0"), ["https://[2001:db8::5]:8080/onvif/device_service"]);
    assert!(entry("0.0.0.0").xaddrs_on(&locals, "eth0").is_empty(), "an IPv4 device does not claim an IPv6 address");
}

#[test]
fn the_list_is_bounded() {
    let locals: Vec<_> = (1..=30).map(|n| local(&format!("10.0.0.{n}"), 24, "eth0")).collect();
    assert_eq!(entry("0.0.0.0").xaddrs_on(&locals, "eth0").len(), MAX_XADDRS);
}
