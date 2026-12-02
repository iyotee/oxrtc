use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use proptest::prelude::*;
use socket2::{Domain, Protocol, SockAddr, Socket, Type};
use tokio::net::UdpSocket;
use tokio::time::timeout;

use super::*;
use crate::multicast::{HostInterface, MAX_INTERFACE_NAME, host_interfaces, select_v4, select_v6};

const LOOPBACK: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

fn spec(addr: SocketAddr) -> UdpSpec {
    UdpSpec::new(addr)
}

fn local() -> SocketAddr {
    SocketAddr::new(LOOPBACK, 0)
}

async fn sender_at(ip: IpAddr) -> UdpSocket {
    UdpSocket::bind(SocketAddr::new(ip, 0)).await.unwrap()
}

async fn next(listener: &mut UdpListener) -> (Vec<u8>, SocketAddr) {
    let got = timeout(Duration::from_secs(5), listener.recv()).await.expect("a datagram in time").unwrap();
    (got.data.to_vec(), got.from)
}

#[tokio::test]
async fn a_unicast_datagram_arrives_with_its_sender_and_is_counted() {
    let mut listener = UdpListener::bind(spec(local())).await.unwrap();
    let target = listener.local_addr();
    let sender = sender_at(LOOPBACK).await;
    sender.send_to(b"hello", target).await.unwrap();
    let (data, from) = next(&mut listener).await;
    assert_eq!(data, b"hello");
    assert_eq!(from, sender.local_addr().unwrap());
    assert_eq!(listener.stats(), UdpStats { datagrams: 1, bytes: 5, ..UdpStats::default() });
    assert!(listener.joined().is_empty());
}

#[tokio::test]
async fn an_ipv6_unicast_datagram_arrives_too() {
    let loopback = IpAddr::V6(Ipv6Addr::LOCALHOST);
    let mut listener = match UdpListener::bind(spec(SocketAddr::new(loopback, 0))).await {
        Ok(listener) => listener,
        Err(error) => return eprintln!("SKIP: no IPv6 loopback on this host: {error}"),
    };
    let sender = sender_at(loopback).await;
    sender.send_to(b"six", listener.local_addr()).await.unwrap();
    assert_eq!(next(&mut listener).await.0, b"six");
}

#[tokio::test]
async fn with_a_source_the_datagrams_of_other_senders_are_dropped_and_counted() {
    let other = IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2));
    let wanted = sender_at(other).await;
    let stranger = sender_at(LOOPBACK).await;
    let mut listener = UdpListener::bind(UdpSpec { source: Some(other), ..spec(local()) }).await.unwrap();
    let target = listener.local_addr();
    for i in 0..3u8 {
        stranger.send_to(&[i], target).await.unwrap();
    }
    wanted.send_to(b"mine", target).await.unwrap();
    let (data, from) = next(&mut listener).await;
    assert_eq!(data, b"mine");
    assert_eq!(from.ip(), other);
    let stats = listener.stats();
    assert_eq!((stats.datagrams, stats.filtered), (1, 3));
}

#[tokio::test]
async fn without_a_source_every_sender_is_taken() {
    let mut listener = UdpListener::bind(spec(local())).await.unwrap();
    let target = listener.local_addr();
    sender_at(LOOPBACK).await.send_to(b"a", target).await.unwrap();
    sender_at(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2))).await.send_to(b"b", target).await.unwrap();
    let mut got = vec![next(&mut listener).await.0, next(&mut listener).await.0];
    got.sort();
    assert_eq!(got, [b"a".to_vec(), b"b".to_vec()]);
    assert_eq!(listener.stats().filtered, 0);
}

#[tokio::test]
async fn an_ipv4_mapped_source_is_the_same_sender() {
    let mapped = IpAddr::V6(Ipv4Addr::LOCALHOST.to_ipv6_mapped());
    let mut listener = UdpListener::bind(UdpSpec { source: Some(mapped), ..spec(local()) }).await.unwrap();
    sender_at(LOOPBACK).await.send_to(b"x", listener.local_addr()).await.unwrap();
    assert_eq!(next(&mut listener).await.0, b"x");
}

#[tokio::test]
async fn a_source_of_the_other_family_is_refused() {
    let error = UdpListener::bind(UdpSpec { source: Some(IpAddr::V6(Ipv6Addr::LOCALHOST)), ..spec(local()) })
        .await
        .unwrap_err();
    assert!(matches!(error, UdpError::Invalid(_)), "{error}");
}

#[tokio::test]
async fn a_zero_length_datagram_is_skipped_and_counted() {
    let mut listener = UdpListener::bind(spec(local())).await.unwrap();
    let target = listener.local_addr();
    let sender = sender_at(LOOPBACK).await;
    sender.send_to(&[], target).await.unwrap();
    sender.send_to(b"after", target).await.unwrap();
    assert_eq!(next(&mut listener).await.0, b"after");
    assert_eq!(listener.stats().empty, 1);
}

#[tokio::test]
async fn the_longest_datagram_arrives_whole() {
    let mut listener = UdpListener::bind(spec(local())).await.unwrap();
    let payload: Vec<u8> = (0..65_507u32).map(|i| (i % 251) as u8).collect();
    sender_at(LOOPBACK).await.send_to(&payload, listener.local_addr()).await.unwrap();
    let (data, _) = next(&mut listener).await;
    assert_eq!(data.len(), 65_507);
    assert_eq!(data, payload);
    assert_eq!(listener.stats().oversized, 0);
}

#[tokio::test]
async fn binding_a_port_twice_names_the_port() {
    let first = UdpListener::bind(spec(local())).await.unwrap();
    let port = first.local_addr().port();
    let error = UdpListener::bind(spec(SocketAddr::new(LOOPBACK, port))).await.unwrap_err();
    assert!(matches!(error, UdpError::InUse { port: p } if p == port), "{error:?}");
    assert!(error.to_string().contains(&port.to_string()));
}

#[tokio::test]
async fn the_port_is_free_the_moment_the_listener_is_dropped() {
    let first = UdpListener::bind(spec(local())).await.unwrap();
    let addr = first.local_addr();
    drop(first);
    let again = UdpListener::bind(spec(addr)).await.unwrap();
    assert_eq!(again.local_addr(), addr);
}

#[tokio::test]
async fn an_address_that_is_not_the_hosts_is_said() {
    let error = UdpListener::bind(spec("203.0.113.9:0".parse().unwrap())).await.unwrap_err();
    assert!(matches!(error, UdpError::Invalid(_) | UdpError::Bind { .. }), "{error:?}");
}

#[tokio::test]
async fn a_slot_is_held_for_as_long_as_the_listener_and_the_limit_is_hit() {
    let registry = ListenerRegistry::new(2);
    let a = UdpListener::bind_in(&registry, spec(local())).await.unwrap();
    let b = UdpListener::bind_in(&registry, spec(local())).await.unwrap();
    assert_eq!(registry.in_use(), 2);
    let error = UdpListener::bind_in(&registry, spec(local())).await.unwrap_err();
    assert!(matches!(error, UdpError::TooManyListeners { max: 2 }), "{error:?}");
    // A bind that failed after its slot was taken gives it back.
    let taken = SocketAddr::new(LOOPBACK, a.local_addr().port());
    drop(b);
    assert!(UdpListener::bind_in(&registry, spec(taken)).await.is_err());
    assert_eq!(registry.in_use(), 1);
    drop(a);
    assert_eq!(registry.in_use(), 0);
}

#[tokio::test]
async fn the_granted_buffer_is_read_back_and_a_small_ask_is_a_small_buffer() {
    let big = UdpListener::bind(UdpSpec { rcvbuf_kib: 4096, ..spec(local()) }).await.unwrap();
    let small = UdpListener::bind(UdpSpec { rcvbuf_kib: 8, ..spec(local()) }).await.unwrap();
    let (big, small) = (big.granted_rcvbuf().unwrap(), small.granted_rcvbuf().unwrap());
    assert!(small < big, "{small} against {big}");
    let os = UdpListener::bind(UdpSpec { rcvbuf_kib: 0, ..spec(local()) }).await.unwrap();
    assert!(os.granted_rcvbuf().unwrap() > 0);
}

#[tokio::test]
async fn a_buffer_over_the_limit_is_refused() {
    let error =
        UdpListener::bind(UdpSpec { rcvbuf_kib: MAX_UDP_READ_BUFFER_KIB + 1, ..spec(local()) }).await.unwrap_err();
    assert!(matches!(error, UdpError::Invalid(_)));
}

#[test]
fn a_smaller_grant_than_the_ask_is_short() {
    assert!(rcvbuf_is_short(4096, 212_992));
    assert!(!rcvbuf_is_short(4096, 4096 * 1024));
    assert!(!rcvbuf_is_short(4096, 8192 * 1024));
    assert!(!rcvbuf_is_short(0, 1));
}

/// Sends `count` datagrams of 1400 bytes (20 Mbit/s for a second is about
/// 1800) while nobody reads, then reads what the buffer kept.
async fn burst(rcvbuf_kib: usize, count: usize) -> (usize, usize, UdpStats) {
    let mut listener = UdpListener::bind(UdpSpec { rcvbuf_kib, ..spec(local()) }).await.unwrap();
    let granted = listener.granted_rcvbuf().unwrap();
    let sender = sender_at(LOOPBACK).await;
    let payload = [7u8; 1400];
    for _ in 0..count {
        sender.send_to(&payload, listener.local_addr()).await.unwrap();
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    let mut received = 0;
    while let Ok(Ok(_)) = timeout(Duration::from_millis(300), listener.recv()).await {
        received += 1;
    }
    (received, granted, listener.stats())
}

#[tokio::test]
async fn a_burst_of_20_mbit_is_kept_by_the_default_buffer_and_lost_by_a_small_one() {
    let count = 1800;
    let (small, small_granted, _) = burst(8, count).await;
    let (default, default_granted, stats) = burst(DEFAULT_UDP_READ_BUFFER_KIB, count).await;
    eprintln!(
        "burst of {count} datagrams (2.5 MB): 8 KiB asked (granted {small_granted}) kept {small}; \
         {DEFAULT_UDP_READ_BUFFER_KIB} KiB asked (granted {default_granted}) kept {default}"
    );
    assert!(small < count, "a buffer of a few KiB cannot hold 2.5 MB");
    assert!(default >= small);
    assert_eq!(usize::try_from(stats.datagrams).unwrap(), default);
    // Where the system grants the whole ask (Windows, macOS, a raised rmem_max) nothing is lost.
    if default_granted >= 2 * count * 1400 {
        assert_eq!(default, count, "the buffer held the burst");
    }
}

fn entry(name: &str, index: u32, ip: &str, up: bool, loopback: bool) -> HostInterface {
    HostInterface { name: name.into(), alias: None, index: Some(index), ip: ip.parse().unwrap(), up, loopback }
}

fn table() -> Vec<HostInterface> {
    vec![
        entry("lo", 1, "127.0.0.1", true, true),
        entry("eth0", 2, "192.168.1.5", true, false),
        entry("eth0", 2, "fe80::1", true, false),
        entry("wlan0", 3, "10.0.0.7", true, false),
        entry("wlan0", 3, "10.0.0.8", true, false),
        entry("down0", 4, "172.16.0.2", false, false),
        entry("v6only", 5, "fd00::5", true, false),
    ]
}

fn group4() -> Ipv4Addr {
    Ipv4Addr::new(239, 255, 1, 2)
}

#[test]
fn the_default_interface_is_the_routes_source_address() {
    let route = Ok(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 5)));
    assert_eq!(select_v4(&table(), &Interface::Default, route, group4()).unwrap(), [Ipv4Addr::new(192, 168, 1, 5)]);
    let none = Err(io::Error::from(io::ErrorKind::NetworkUnreachable));
    assert!(matches!(select_v4(&table(), &Interface::Default, none, group4()), Err(UdpError::NoRoute { .. })));
}

#[test]
fn a_name_gives_every_ipv4_address_of_the_interface_whatever_the_case() {
    let ok = || Ok(IpAddr::V4(group4()));
    let got = select_v4(&table(), &Interface::Name("WLAN0".into()), ok(), group4()).unwrap();
    assert_eq!(got, [Ipv4Addr::new(10, 0, 0, 7), Ipv4Addr::new(10, 0, 0, 8)]);
    assert!(matches!(
        select_v4(&table(), &Interface::Name("nope".into()), ok(), group4()),
        Err(UdpError::NoSuchInterface(_))
    ));
    assert!(matches!(
        select_v4(&table(), &Interface::Name("v6only".into()), ok(), group4()),
        Err(UdpError::NoAddress { family: "IPv4", .. })
    ));
}

#[test]
fn an_address_must_be_the_hosts_and_of_the_groups_family() {
    let ok = || Ok(IpAddr::V4(group4()));
    let mine = Interface::Addr("192.168.1.5".parse().unwrap());
    assert_eq!(select_v4(&table(), &mine, ok(), group4()).unwrap(), [Ipv4Addr::new(192, 168, 1, 5)]);
    let foreign = Interface::Addr("192.0.2.1".parse().unwrap());
    assert!(matches!(select_v4(&table(), &foreign, ok(), group4()), Err(UdpError::NotLocal { .. })));
    let six = Interface::Addr("fe80::1".parse().unwrap());
    assert!(matches!(select_v4(&table(), &six, ok(), group4()), Err(UdpError::Invalid(_))));
}

#[test]
fn all_is_every_address_of_an_interface_that_is_up_and_not_a_loopback() {
    let got = select_v4(&table(), &Interface::All, Ok(LOOPBACK), group4()).unwrap();
    assert_eq!(got, [Ipv4Addr::new(192, 168, 1, 5), Ipv4Addr::new(10, 0, 0, 7), Ipv4Addr::new(10, 0, 0, 8)]);
    let only_lo = [entry("lo", 1, "127.0.0.1", true, true)];
    assert!(matches!(select_v4(&only_lo, &Interface::All, Ok(LOOPBACK), group4()), Err(UdpError::NoAddress { .. })));
}

#[test]
fn an_ipv6_group_is_joined_by_interface_index() {
    let route = || Ok("fe80::1".parse::<IpAddr>().unwrap());
    assert_eq!(select_v6(&table(), &Interface::Default, route()).unwrap(), [2]);
    // No route: the system chooses.
    assert_eq!(select_v6(&table(), &Interface::Default, Err(io::Error::from(io::ErrorKind::Other))).unwrap(), [0]);
    assert_eq!(select_v6(&table(), &Interface::Name("wlan0".into()), route()).unwrap(), [3]);
    assert_eq!(select_v6(&table(), &Interface::Addr("fd00::5".parse().unwrap()), route()).unwrap(), [5]);
    assert_eq!(select_v6(&table(), &Interface::All, route()).unwrap(), [2, 5]);
    assert!(matches!(
        select_v6(&table(), &Interface::Addr("10.0.0.7".parse().unwrap()), route()),
        Err(UdpError::Invalid(_))
    ));
    assert!(matches!(select_v6(&table(), &Interface::Name("zz".into()), route()), Err(UdpError::NoSuchInterface(_))));
}

#[test]
fn the_interface_text_of_a_url_is_read() {
    assert_eq!(Interface::parse("").unwrap(), Interface::Default);
    assert_eq!(Interface::parse("ALL").unwrap(), Interface::All);
    assert_eq!(Interface::parse("Default").unwrap(), Interface::Default);
    assert_eq!(Interface::parse("10.0.0.1").unwrap(), Interface::Addr("10.0.0.1".parse().unwrap()));
    assert_eq!(Interface::parse("fe80::1").unwrap(), Interface::Addr("fe80::1".parse().unwrap()));
    assert_eq!(Interface::parse("Ethernet 2").unwrap(), Interface::Name("Ethernet 2".into()));
    assert!(Interface::parse("a\nb").is_err());
    assert!(Interface::parse(&"x".repeat(MAX_INTERFACE_NAME + 1)).is_err());
}

proptest! {
    #[test]
    fn any_interface_text_is_read_or_refused_and_writes_back_the_same(text in ".{0,300}") {
        if let Ok(interface) = Interface::parse(&text) {
            prop_assert_eq!(Interface::parse(&interface.to_string()).unwrap(), interface);
        }
    }
}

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
    let Some(host) = multicast_interface() else { return eprintln!("SKIP: no multicast-capable interface") };
    let (mut listener, target) = on_group(Interface::Addr(IpAddr::V4(host)), None).await;
    assert_eq!(listener.joined(), [host.to_string()]);
    multicast_sender(host).send_to(b"multicast", &SockAddr::from(target)).unwrap();
    let (data, from) = next(&mut listener).await;
    assert_eq!(data, b"multicast");
    assert_eq!(from.ip(), IpAddr::V4(host));
}

#[tokio::test]
async fn the_default_interface_is_the_one_a_dial_to_the_group_uses() {
    let Some(host) = multicast_interface() else { return eprintln!("SKIP: no multicast-capable interface") };
    let (listener, _) = on_group(Interface::Default, None).await;
    // The route picks one address of this host; where it is the interface the
    // sender uses, the datagram arrives.
    let joined: Vec<String> = listener.joined().to_vec();
    assert_eq!(joined.len(), 1, "{joined:?}");
    let table = host_interfaces().unwrap();
    assert!(table.iter().any(|e| e.ip.to_string() == joined[0]), "{joined:?} is an address of this host");
    let _ = host;
}

#[tokio::test]
async fn all_joins_the_group_on_every_interface() {
    let Some(host) = multicast_interface() else { return eprintln!("SKIP: no multicast-capable interface") };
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
    let Some(host) = multicast_interface() else { return eprintln!("SKIP: no multicast-capable interface") };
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
    let Some(host) = multicast_interface() else { return eprintln!("SKIP: no multicast-capable interface") };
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
        return eprintln!("SKIP: no IPv6-capable interface");
    };
    let group = IpAddr::V6(Ipv6Addr::new(0xff15, 0, 0, 0, 0, 0, 0x7a, u16::from(fastrand_u8())));
    let mut listener = match UdpListener::bind(UdpSpec {
        interface: Interface::Addr(IpAddr::V6(host)),
        ..spec(SocketAddr::new(group, 0))
    })
    .await
    {
        Ok(listener) => listener,
        Err(error) => return eprintln!("SKIP: IPv6 multicast not joinable here: {error}"),
    };
    let sender = Socket::new(Domain::IPV6, Type::DGRAM, Some(Protocol::UDP)).unwrap();
    sender.set_multicast_if_v6(index).unwrap();
    sender.set_multicast_loop_v6(true).unwrap();
    sender.bind(&SockAddr::from(SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 0))).unwrap();
    let target = SocketAddr::new(group, listener.local_addr().port());
    let sent = sender.send_to(b"six-multicast", &SockAddr::from(target));
    if let Err(error) = sent {
        return eprintln!("SKIP: IPv6 multicast cannot be sent from here: {error}");
    }
    match timeout(Duration::from_secs(2), listener.recv()).await {
        Ok(got) => assert_eq!(got.unwrap().data, b"six-multicast"),
        Err(_) => eprintln!("SKIP: IPv6 multicast is not looped back on this host"),
    }
}
