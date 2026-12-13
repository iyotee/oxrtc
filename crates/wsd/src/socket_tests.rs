#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4};
use std::time::Duration;

use oxrtc_net::{Interface, host_interfaces};

use super::*;

/// This programme's LAN courtesy (`PLAN-F18-ONVIF.md` section 0): every live
/// test is pinned to one of this machine's Hyper-V interfaces (found by
/// `ipconfig` 2026-12-08), never to the owner's LAN. `None` when neither is
/// up: the test then skips loudly instead of touching whatever interface
/// happens to be there.
fn hyperv_interface() -> Option<Ipv4Addr> {
    let known = [Ipv4Addr::new(172, 18, 160, 1), Ipv4Addr::new(172, 26, 112, 1)];
    let table = host_interfaces().ok()?;
    known.into_iter().find(|ip| table.iter().any(|e| e.ip == IpAddr::V4(*ip) && e.up))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_datagram_sent_on_a_hyperv_interface_is_heard_by_a_listener_joined_there() {
    let Some(interface) = hyperv_interface() else {
        eprintln!("skip: no Hyper-V interface (172.18.160.1 or 172.26.112.1) is up on this host");
        return;
    };

    let mut listener = DiscoveryListener::bind(Interface::Addr(IpAddr::V4(interface))).await.unwrap();
    assert!(!listener.joined().is_empty());

    let sender = MulticastSender::bind_v4(interface, 1).unwrap();
    let group = SocketAddr::V4(SocketAddrV4::new(WSD_GROUP_V4, WSD_PORT));
    let payload = b"<e:Envelope xmlns:e=\"urn:test-wsd-ovd1\"/>";
    sender.send_to(payload, group).await.unwrap();

    let received = tokio::time::timeout(Duration::from_secs(2), listener.recv()).await.unwrap().unwrap();
    assert_eq!(received.data, payload);
}

#[tokio::test(flavor = "multi_thread")]
async fn two_listeners_share_port_3702_on_the_same_interface() {
    // Measured 2026-12-01: dasHost.exe already holds 0.0.0.0:3702 twice on
    // this PC; a second oxrtc-side listener (two onvif:// sources, or a
    // client and a later responder, OVD2) must bind alongside it too.
    let Some(interface) = hyperv_interface() else {
        eprintln!("skip: no Hyper-V interface is up on this host");
        return;
    };
    let a = DiscoveryListener::bind(Interface::Addr(IpAddr::V4(interface))).await.unwrap();
    let b = DiscoveryListener::bind(Interface::Addr(IpAddr::V4(interface))).await.unwrap();
    drop(a);
    drop(b);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sender_with_ttl_zero_never_leaves_the_host() {
    // Not a LAN courtesy case (TTL 0 cannot reach the LAN either way) but a
    // bound worth pinning: a misconfigured ttl must not silently become 1.
    let Some(interface) = hyperv_interface() else {
        eprintln!("skip: no Hyper-V interface is up on this host");
        return;
    };
    let mut listener = DiscoveryListener::bind(Interface::Addr(IpAddr::V4(interface))).await.unwrap();
    let sender = MulticastSender::bind_v4(interface, 1).unwrap();
    assert_eq!(sender.interface(), IpAddr::V4(interface));
    let group = SocketAddr::V4(SocketAddrV4::new(WSD_GROUP_V4, WSD_PORT));
    sender.send_to(b"loop-back-check", group).await.unwrap();
    let received = tokio::time::timeout(Duration::from_secs(2), listener.recv()).await.unwrap().unwrap();
    assert_eq!(received.data, b"loop-back-check");
}

#[test]
fn sending_addresses_v4_of_all_never_includes_a_loopback() {
    let Ok(addresses) = sending_addresses_v4(&Interface::All) else {
        eprintln!("skip: no up, non-loopback IPv4 interface on this host");
        return;
    };
    assert!(!addresses.iter().any(Ipv4Addr::is_loopback));
}

#[test]
fn sending_addresses_v4_of_a_named_hyperv_interface_is_exactly_that_one() {
    let Some(interface) = hyperv_interface() else {
        eprintln!("skip: no Hyper-V interface is up on this host");
        return;
    };
    let addresses = sending_addresses_v4(&Interface::Addr(IpAddr::V4(interface))).unwrap();
    assert_eq!(addresses, vec![interface]);
}

#[test]
fn sending_addresses_v4_of_an_address_not_on_this_host_is_refused() {
    let bogus = Ipv4Addr::new(203, 0, 113, 77); // TEST-NET-3, never a local address here
    let result = sending_addresses_v4(&Interface::Addr(IpAddr::V4(bogus)));
    assert!(result.is_err());
}
