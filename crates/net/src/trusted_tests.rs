// Test code: a failed expectation is a panic by design.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use super::*;

fn ip(text: &str) -> IpAddr {
    text.parse().unwrap()
}

fn list(entries: &[&str]) -> TrustedProxies {
    TrustedProxies::parse(entries).unwrap()
}

#[test]
fn an_address_alone_is_its_own_network() {
    let one = Cidr::parse("192.168.1.5").unwrap();
    assert!(one.contains(ip("192.168.1.5")));
    assert!(!one.contains(ip("192.168.1.6")));
    let six = Cidr::parse("::1").unwrap();
    assert!(six.contains(ip("::1")));
    assert!(!six.contains(ip("::2")));
}

#[test]
fn a_network_holds_its_hosts_and_no_others() {
    let net = Cidr::parse("10.0.0.0/8").unwrap();
    assert!(net.contains(ip("10.255.255.255")) && net.contains(ip("10.0.0.0")));
    assert!(!net.contains(ip("11.0.0.0")) && !net.contains(ip("9.255.255.255")));
    let odd = Cidr::parse("172.16.5.77/20").unwrap();
    assert_eq!(odd.to_string(), "172.16.0.0/20", "host bits are cleared");
    assert!(odd.contains(ip("172.16.15.1")) && !odd.contains(ip("172.16.16.0")));
    let all = Cidr::parse("0.0.0.0/0").unwrap();
    assert!(all.contains(ip("8.8.8.8")) && !all.contains(ip("::1")));
    let six = Cidr::parse("fd00::/8").unwrap();
    assert!(six.contains(ip("fd12:3456::1")) && !six.contains(ip("fe80::1")));
}

#[test]
fn an_ipv4_peer_of_a_dual_stack_socket_is_its_ipv4_address() {
    let net = Cidr::parse("127.0.0.0/8").unwrap();
    assert!(net.contains(ip("::ffff:127.0.0.1")));
    let mapped = Cidr::parse("::ffff:10.0.0.0/104").unwrap();
    assert!(mapped.contains(ip("10.1.2.3")) && mapped.contains(ip("::ffff:10.1.2.3")));
    assert!(!mapped.contains(ip("11.0.0.1")));
}

#[test]
fn entries_that_are_not_networks_are_refused() {
    for bad in
        ["", " ", "nginx", "10.0.0.0/33", "10.0.0.0/", "10.0.0.0/-1", "10.0.0.0/8/8", "::1/129", "1.2.3", "10.0.0.0/ 8"]
    {
        assert!(Cidr::parse(bad).is_err(), "{bad:?}");
    }
    assert_eq!(Cidr::parse("10.0.0.0/33"), Err(TrustedError::BadPrefix));
    assert_eq!(Cidr::parse("nginx"), Err(TrustedError::NotAnAddress));
    assert!(Cidr::parse(&"1".repeat(100)).is_err());
}

#[test]
fn a_list_names_the_entry_it_refuses_and_is_bounded() {
    let err = TrustedProxies::parse(&["10.0.0.1", "nope", "10.0.0.2"]).unwrap_err();
    assert_eq!(err, (1, TrustedError::NotAnAddress));
    let many: Vec<String> = (0..MAX_TRUSTED_PROXIES).map(|i| format!("10.0.0.{i}")).collect();
    assert_eq!(TrustedProxies::parse(&many).unwrap().len(), MAX_TRUSTED_PROXIES);
    let too_many: Vec<String> = (0..=MAX_TRUSTED_PROXIES).map(|i| format!("10.0.{i}.1")).collect();
    assert_eq!(TrustedProxies::parse(&too_many).unwrap_err().1, TrustedError::TooMany);
    assert!(TrustedProxies::default().is_empty() && !TrustedProxies::default().contains(ip("127.0.0.1")));
}

#[test]
fn hops_are_read_as_proxies_write_them() {
    assert_eq!(hop_address("203.0.113.7"), Some(ip("203.0.113.7")));
    assert_eq!(hop_address(" 203.0.113.7 "), Some(ip("203.0.113.7")));
    assert_eq!(hop_address("203.0.113.7:4711"), Some(ip("203.0.113.7")));
    assert_eq!(hop_address("2001:db8::1"), Some(ip("2001:db8::1")));
    assert_eq!(hop_address("[2001:db8::1]"), Some(ip("2001:db8::1")));
    assert_eq!(hop_address("[2001:db8::1]:4711"), Some(ip("2001:db8::1")));
    assert_eq!(hop_address("\"[2001:db8::1]:4711\""), Some(ip("2001:db8::1")));
    for bad in [
        "",
        "unknown",
        "_hidden",
        "203.0.113.7:",
        "203.0.113.7:99999",
        "[2001:db8::1",
        "[2001:db8::1]x",
        "1.2.3",
        "a:b",
        "203.0.113.7:4711:1",
    ] {
        assert_eq!(hop_address(bad), None, "{bad:?}");
    }
}

fn client(peer: &str, trusted: &TrustedProxies, xff: &[&str]) -> IpAddr {
    client_address(ip(peer), trusted, Forwarding { forwarded_for: xff, ..Forwarding::default() })
}

#[test]
fn a_peer_that_is_not_listed_is_never_believed() {
    let trusted = list(&["10.0.0.0/8"]);
    assert_eq!(client("192.168.1.9", &trusted, &["1.2.3.4"]), ip("192.168.1.9"));
    assert_eq!(client("192.168.1.9", &TrustedProxies::default(), &["1.2.3.4"]), ip("192.168.1.9"));
}

#[test]
fn a_listed_peer_names_the_client() {
    let trusted = list(&["10.0.0.1"]);
    assert_eq!(client("10.0.0.1", &trusted, &["203.0.113.7"]), ip("203.0.113.7"));
    // Nothing said: the proxy itself.
    assert_eq!(client("10.0.0.1", &trusted, &[]), ip("10.0.0.1"));
}

#[test]
fn the_first_hop_from_the_right_that_is_not_listed_is_the_client() {
    let trusted = list(&["10.0.0.0/8"]);
    // The client wrote 6.6.6.6 itself; the first proxy added what it saw.
    assert_eq!(client("10.0.0.1", &trusted, &["6.6.6.6, 203.0.113.7, 10.0.0.2"]), ip("203.0.113.7"));
    // Several header lines are one list, the last line the right-most.
    assert_eq!(client("10.0.0.1", &trusted, &["6.6.6.6", "203.0.113.7, 10.0.0.2"]), ip("203.0.113.7"));
    // A forger's own list to the left is never read.
    assert_eq!(client("10.0.0.1", &trusted, &["10.0.0.7, 198.51.100.1"]), ip("198.51.100.1"));
}

#[test]
fn a_chain_of_listed_proxies_ends_at_its_left_most() {
    let trusted = list(&["10.0.0.0/8"]);
    assert_eq!(client("10.0.0.1", &trusted, &["10.0.0.9, 10.0.0.8"]), ip("10.0.0.9"));
}

#[test]
fn a_hop_that_is_not_an_address_ends_the_walk_at_its_right() {
    let trusted = list(&["10.0.0.0/8"]);
    assert_eq!(client("10.0.0.1", &trusted, &["203.0.113.7, unknown, 10.0.0.2"]), ip("10.0.0.2"));
    assert_eq!(client("10.0.0.1", &trusted, &["203.0.113.7, <script>"]), ip("10.0.0.1"));
    assert_eq!(client("10.0.0.1", &trusted, &[""]), ip("10.0.0.1"));
}

#[test]
fn the_walk_is_bounded() {
    let trusted = list(&["10.0.0.0/8"]);
    let long = format!("203.0.113.7{}", ", 10.0.0.2".repeat(MAX_HOPS + 10));
    assert_eq!(client("10.0.0.1", &trusted, &[&long]), ip("10.0.0.2"));
}

#[test]
fn forwarded_and_x_real_ip_are_read_when_x_forwarded_for_is_absent() {
    let trusted = list(&["10.0.0.0/8"]);
    let peer = ip("10.0.0.1");
    let by = |forwarded: &[&str], real_ip: Option<&str>| {
        client_address(peer, &trusted, Forwarding { forwarded_for: &[], forwarded, real_ip })
    };
    assert_eq!(by(&["for=203.0.113.7;proto=https"], None), ip("203.0.113.7"));
    assert_eq!(by(&["for=\"[2001:db8::1]:4711\", for=10.0.0.2;by=10.0.0.1"], None), ip("2001:db8::1"));
    assert_eq!(by(&["For=203.0.113.7"], None), ip("203.0.113.7"));
    assert_eq!(by(&["for=_hidden"], None), peer);
    assert_eq!(by(&[], Some("203.0.113.8")), ip("203.0.113.8"));
    // X-Forwarded-For wins over the others.
    let both = Forwarding { forwarded_for: &["203.0.113.7"], forwarded: &["for=1.1.1.1"], real_ip: Some("2.2.2.2") };
    assert_eq!(client_address(peer, &trusted, both), ip("203.0.113.7"));
}

#[test]
fn a_ported_ipv4_peer_of_a_dual_stack_socket_is_trusted() {
    let trusted = list(&["127.0.0.1"]);
    assert_eq!(client("::ffff:127.0.0.1", &trusted, &["203.0.113.7"]), ip("203.0.113.7"));
}
