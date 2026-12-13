//! Multicast groups on this host's real interfaces, and the addresses that
//! mean nothing without one (link-local).

use std::net::SocketAddrV6;

use socket2::{Domain, Protocol, SockAddr, Socket, Type};

use super::*;
use crate::multicast::host_interfaces;

/// The first interface of this host that can carry a multicast datagram:
/// up, not a loopback, with an IPv4 address.
fn multicast_interface() -> Option<Ipv4Addr> {
    host_interfaces().ok()?.into_iter().find_map(|e| match e.ip {
        IpAddr::V4(ip) if e.up && !e.loopback && !ip.is_link_local() => Some(ip),
        _ => None,
    })
}

fn multicast_sender(from: Ipv4Addr) -> Socket {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP)).unwrap();
    socket.bind(&SockAddr::from(SocketAddr::new(IpAddr::V4(from), 0))).unwrap();
    socket.set_multicast_if_v4(&from).unwrap();
    socket.set_multicast_loop_v4(true).unwrap();
    socket.set_multicast_ttl_v4(1).unwrap();
    socket
}

fn group_for_test() -> Ipv4Addr {
    Ipv4Addr::new(239, 255, fastrand_u8(), fastrand_u8())
}

fn fastrand_u8() -> u8 {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(7, |d| d.subsec_nanos());
    u8::try_from(nanos % 250).unwrap_or(1).max(1)
}

/// A listener on a group of the test's own, and where to send to reach it.
async fn on_group(interface: Interface, source: Option<IpAddr>) -> (UdpListener, SocketAddr) {
    let group = IpAddr::V4(group_for_test());
    let listener = UdpListener::bind(UdpSpec { source, interface, ..spec(SocketAddr::new(group, 0)) }).await.unwrap();
    let target = SocketAddr::new(group, listener.local_addr().port());
    assert_eq!(listener.group(), Some(group));
    (listener, target)
}

#[tokio::test]
async fn a_multicast_group_is_joined_on_the_interface_of_an_address() {
    let Some(host) = multicast_interface() else { return skip("no multicast-capable interface") };
    let (mut listener, target) = on_group(Interface::Addr(IpAddr::V4(host)), None).await;
    assert_eq!(listener.joined(), [host.to_string()]);
    multicast_sender(host).send_to(b"multicast", &SockAddr::from(target)).unwrap();
    let (data, from) = next(&mut listener).await;
    assert_eq!(data, b"multicast");
    assert_eq!(from.ip(), IpAddr::V4(host));
}

#[tokio::test]
async fn the_default_interface_is_the_one_a_dial_to_the_group_uses() {
    if multicast_interface().is_none() {
        return skip("no multicast-capable interface");
    }
    let (mut listener, target) = on_group(Interface::Default, None).await;
    let joined: Vec<String> = listener.joined().to_vec();
    assert_eq!(joined.len(), 1, "{joined:?}");
    let table = host_interfaces().unwrap();
    assert!(table.iter().any(|e| e.ip.to_string() == joined[0]), "{joined:?} is an address of this host");
    // What the route picked is where a sender of this host leaves from: the
    // datagram it sends from there arrives (the join was not merely accepted).
    let routed: Ipv4Addr = joined[0].parse().unwrap();
    multicast_sender(routed).send_to(b"routed", &SockAddr::from(target)).unwrap();
    assert_eq!(next(&mut listener).await.0, b"routed");
}

#[tokio::test]
async fn all_joins_the_group_on_every_interface() {
    let Some(host) = multicast_interface() else { return skip("no multicast-capable interface") };
    let (mut listener, target) = on_group(Interface::All, None).await;
    assert!(listener.joined().contains(&host.to_string()), "{:?}", listener.joined());
    multicast_sender(host).send_to(b"all", &SockAddr::from(target)).unwrap();
    assert_eq!(next(&mut listener).await.0, b"all");
}

#[tokio::test]
async fn an_unknown_interface_name_is_refused_before_anything_is_joined() {
    let group = SocketAddr::new(IpAddr::V4(group_for_test()), 0);
    let error = UdpListener::bind(UdpSpec { interface: Interface::Name("no-such-interface".into()), ..spec(group) })
        .await
        .unwrap_err();
    assert!(matches!(error, UdpError::NoSuchInterface(_)), "{error:?}");
}

#[tokio::test]
async fn two_listeners_share_a_group_and_both_get_each_datagram() {
    let Some(host) = multicast_interface() else { return skip("no multicast-capable interface") };
    let (mut first, target) = on_group(Interface::Addr(IpAddr::V4(host)), None).await;
    let mut second = UdpListener::bind(UdpSpec {
        interface: Interface::Addr(IpAddr::V4(host)),
        ..spec(SocketAddr::new(target.ip(), target.port()))
    })
    .await
    .unwrap();
    multicast_sender(host).send_to(b"both", &SockAddr::from(target)).unwrap();
    assert_eq!(next(&mut first).await.0, b"both");
    assert_eq!(next(&mut second).await.0, b"both");
}

#[tokio::test]
async fn a_source_specific_membership_takes_the_named_sender_and_not_another() {
    let Some(host) = multicast_interface() else { return skip("no multicast-capable interface") };
    let (mut listener, target) = on_group(Interface::Addr(IpAddr::V4(host)), Some(IpAddr::V4(host))).await;
    let sender = multicast_sender(host);
    sender.send_to(b"ssm", &SockAddr::from(target)).unwrap();
    let (data, from) = next(&mut listener).await;
    assert_eq!((data.as_slice(), from.ip()), (&b"ssm"[..], IpAddr::V4(host)));

    // A listener that wants another sender is given nothing from this one.
    let (mut other, target) =
        on_group(Interface::Addr(IpAddr::V4(host)), Some(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 77)))).await;
    sender.send_to(b"unwanted", &SockAddr::from(target)).unwrap();
    assert!(timeout(Duration::from_millis(500), other.recv()).await.is_err(), "nothing from another sender");
}

#[tokio::test]
async fn an_ipv6_group_is_joined_by_index_and_read() {
    let Some((host, index)) = host_interfaces().unwrap().into_iter().find_map(|e| match (e.ip, e.index) {
        (IpAddr::V6(ip), Some(index)) if e.up && !e.loopback && !ip.is_unspecified() => Some((ip, index)),
        _ => None,
    }) else {
        return skip("no IPv6-capable interface");
    };
    let group = IpAddr::V6(Ipv6Addr::new(0xff15, 0, 0, 0, 0, 0, 0x7a, u16::from(fastrand_u8())));
    let mut listener = match UdpListener::bind(UdpSpec {
        interface: Interface::Addr(IpAddr::V6(host)),
        ..spec(SocketAddr::new(group, 0))
    })
    .await
    {
        Ok(listener) => listener,
        Err(error) => return skip(&format!("IPv6 multicast not joinable here: {error}")),
    };
    let sender = Socket::new(Domain::IPV6, Type::DGRAM, Some(Protocol::UDP)).unwrap();
    sender.set_multicast_if_v6(index).unwrap();
    sender.set_multicast_loop_v6(true).unwrap();
    sender.bind(&SockAddr::from(SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 0))).unwrap();
    let target = SocketAddr::new(group, listener.local_addr().port());
    let sent = sender.send_to(b"six-multicast", &SockAddr::from(target));
    if let Err(error) = sent {
        return skip(&format!("IPv6 multicast cannot be sent from here: {error}"));
    }
    match timeout(Duration::from_secs(2), listener.recv()).await {
        Ok(got) => assert_eq!(got.unwrap().data, b"six-multicast"),
        Err(_) => skip("IPv6 multicast is not looped back on this host"),
    }
}

/// Nothing more comes for half a second.
async fn nothing_more(listener: &mut UdpListener) {
    assert!(timeout(Duration::from_millis(500), listener.recv()).await.is_err(), "another group's datagram came in");
}

#[tokio::test]
async fn two_groups_on_one_port_do_not_mix() {
    let Some(host) = multicast_interface() else { return skip("no multicast-capable interface") };
    let interface = Interface::Addr(IpAddr::V4(host));
    let (mut first, target) = on_group(interface.clone(), None).await;
    let [a, b, c, d] = match target.ip() {
        IpAddr::V4(ip) => ip.octets(),
        IpAddr::V6(_) => return,
    };
    let other = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(a, b, c, d.wrapping_add(1).max(1))), target.port());
    let mut second = UdpListener::bind(UdpSpec { interface, ..spec(other) }).await.unwrap();
    let sender = multicast_sender(host);
    sender.send_to(b"first", &SockAddr::from(target)).unwrap();
    sender.send_to(b"second", &SockAddr::from(other)).unwrap();
    assert_eq!(next(&mut first).await.0, b"first");
    assert_eq!(next(&mut second).await.0, b"second");
    nothing_more(&mut first).await;
    nothing_more(&mut second).await;
}

/// An interface of this host with an IPv6 address and an index, the
/// link-local ones first when `linked` says so.
fn ipv6_interface(linked: bool) -> Option<(Ipv6Addr, u32)> {
    host_interfaces().ok()?.into_iter().find_map(|e| match (e.ip, e.index) {
        (IpAddr::V6(ip), Some(index)) if e.up && !e.loopback => {
            let [first, ..] = ip.segments();
            (!linked || first & 0xffc0 == 0xfe80).then_some((ip, index))
        }
        _ => None,
    })
}

fn ipv6_sender(index: u32) -> Socket {
    let socket = Socket::new(Domain::IPV6, Type::DGRAM, Some(Protocol::UDP)).unwrap();
    socket.set_multicast_if_v6(index).unwrap();
    socket.set_multicast_loop_v6(true).unwrap();
    socket.bind(&SockAddr::from(SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 0))).unwrap();
    socket
}

/// Two listeners, on `ff1x::7b:n` and `ff1x::7b:n+1` and one port, each given
/// its own group's datagram and no other. `scope` is the group's scope nibble.
async fn two_ipv6_groups(scope: u16) {
    let Some((host, index)) = ipv6_interface(scope <= 2) else {
        return skip("no IPv6-capable interface");
    };
    let interface = Interface::Addr(IpAddr::V6(host));
    let group = |n: u16| Ipv6Addr::new(0xff10 | scope, 0, 0, 0, 0, 0, 0x7b, n);
    let n = u16::from(fastrand_u8());
    let bind = |addr| UdpListener::bind(UdpSpec { interface: interface.clone(), ..spec(addr) });
    let mut first = match bind(SocketAddr::new(IpAddr::V6(group(n)), 0)).await {
        Ok(listener) => listener,
        Err(error) => return skip(&format!("IPv6 multicast not joinable here: {error}")),
    };
    let port = first.local_addr().port();
    let mut second = bind(SocketAddr::new(IpAddr::V6(group(n + 1)), port)).await.unwrap();
    let sender = ipv6_sender(index);
    for (payload, n) in [(&b"first"[..], n), (&b"second"[..], n + 1)] {
        let linked = if scope <= 2 { index } else { 0 };
        let target = SocketAddr::V6(SocketAddrV6::new(group(n), port, 0, linked));
        if let Err(error) = sender.send_to(payload, &SockAddr::from(target)) {
            return skip(&format!("IPv6 multicast cannot be sent from here: {error}"));
        }
    }
    match timeout(Duration::from_secs(2), first.recv()).await {
        Ok(got) => assert_eq!(got.unwrap().data, b"first"),
        Err(_) => return skip("IPv6 multicast is not looped back on this host"),
    }
    assert_eq!(next(&mut second).await.0, b"second");
    nothing_more(&mut first).await;
    nothing_more(&mut second).await;
}

#[tokio::test]
async fn two_ipv6_groups_on_one_port_do_not_mix() {
    two_ipv6_groups(5).await;
}

#[tokio::test]
async fn two_link_local_groups_on_one_port_do_not_mix() {
    two_ipv6_groups(2).await;
}

#[tokio::test]
async fn a_link_local_address_is_bound_with_its_scope_and_read() {
    let Some((host, index)) = ipv6_interface(true) else { return skip("no link-local address") };
    let scoped = SocketAddr::V6(SocketAddrV6::new(host, 0, 0, index));
    let mut listener = match UdpListener::bind(spec(scoped)).await {
        Ok(listener) => listener,
        // A tentative or down address cannot be bound: not what is tested.
        Err(UdpError::NotLocal { .. } | UdpError::Invalid(_)) => return skip(&format!("{host} cannot be bound now")),
        Err(error) => panic!("a link-local address with its scope is refused: {error}"),
    };
    let sender = Socket::new(Domain::IPV6, Type::DGRAM, Some(Protocol::UDP)).unwrap();
    sender.bind(&SockAddr::from(scoped)).unwrap();
    let target = SocketAddr::V6(SocketAddrV6::new(host, listener.local_addr().port(), 0, index));
    sender.send_to(b"link", &SockAddr::from(target)).unwrap();
    assert_eq!(next(&mut listener).await.0, b"link");
}

/// A datagram sent straight to the host at a group's port, not to the group:
/// where the socket is bound to the group (Linux and the BSDs) it never comes;
/// on Windows, which cannot bind a group, it does, and `source` is what keeps
/// it out. The documents (D71, THREAT_MODEL) say both; this holds them to it.
#[tokio::test]
async fn a_datagram_sent_straight_to_the_host_reaches_a_group_listener_only_on_windows() {
    let Some(host) = multicast_interface() else { return skip("no multicast-capable interface") };
    let interface = Interface::Addr(IpAddr::V4(host));
    let (mut open, target) = on_group(interface.clone(), None).await;
    let straight = SocketAddr::new(IpAddr::V4(host), target.port());
    sender_at(IpAddr::V4(host)).await.send_to(b"straight", straight).await.unwrap();
    let got = timeout(Duration::from_millis(700), open.recv()).await;
    if cfg!(windows) {
        assert_eq!(got.expect("Windows gives it to the group's listener").unwrap().data, b"straight");
    } else {
        assert!(got.is_err(), "a socket bound to its group takes the group's datagrams alone");
    }

    // With a source other than the sender, it is dropped and counted there.
    let wanted = Some(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 77)));
    let (mut filtered, target) = on_group(interface, wanted).await;
    let straight = SocketAddr::new(IpAddr::V4(host), target.port());
    sender_at(IpAddr::V4(host)).await.send_to(b"straight", straight).await.unwrap();
    assert!(timeout(Duration::from_millis(700), filtered.recv()).await.is_err(), "nothing is taken");
    assert_eq!(filtered.stats().filtered, u64::from(cfg!(windows)), "{:?}", filtered.stats());
}
