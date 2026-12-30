use std::net::Ipv4Addr;

use super::*;

const IP: IpAddr = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 10));
const OTHER: IpAddr = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 11));

fn block(source: u32) -> Block {
    Block { source, fraction_lost: 9, cumulative_lost: 4, highest_seq: 100, jitter: 77 }
}

fn report(reporter: u32, source: u32) -> Vec<Packet> {
    vec![Packet::Report { reporter, blocks: vec![block(source)] }]
}

fn table() -> Arc<Table> {
    Arc::new(Table::default())
}

#[test]
fn a_report_about_our_stream_from_its_client_keeps_the_session_alive() {
    let table = table();
    let session = Session::new();
    let _reg = table.register(IP, (5000, 5001), 0xAA, &session).unwrap();
    assert!(session.last_report().is_none());
    assert_eq!(table.take_rtcp(IP, 5001, &report(7, 0xAA)), Taken::Report);
    assert!(session.last_report().is_some());
    let stats = session.stats();
    assert_eq!((stats.reports, stats.fraction_lost, stats.cumulative_lost, stats.jitter), (1, 9, 4, 77));
}

#[test]
fn a_report_from_a_stranger_or_about_another_stream_is_nobodys() {
    let table = table();
    let session = Session::new();
    let _reg = table.register(IP, (5000, 5001), 0xAA, &session).unwrap();
    // Another address, another port, the RTP port instead of the RTCP one.
    assert_eq!(table.take_rtcp(OTHER, 5001, &report(7, 0xAA)), Taken::Stranger);
    assert_eq!(table.take_rtcp(IP, 6001, &report(7, 0xAA)), Taken::Stranger);
    assert_eq!(table.take_rtcp(IP, 5000, &report(7, 0xAA)), Taken::Stranger);
    // The right place, a stream that is not ours: a spoofer who cannot read
    // ours does not know the SSRC.
    assert_eq!(table.take_rtcp(IP, 5001, &report(7, 0xBB)), Taken::Foreign);
    assert!(session.last_report().is_none());
    assert_eq!(session.stats().reports, 0);
}

#[test]
fn the_reporter_is_the_one_that_spoke_first() {
    let table = table();
    let session = Session::new();
    let _reg = table.register(IP, (5000, 5001), 0xAA, &session).unwrap();
    assert_eq!(table.take_rtcp(IP, 5001, &report(7, 0xAA)), Taken::Report);
    assert_eq!(table.take_rtcp(IP, 5001, &report(8, 0xAA)), Taken::Foreign);
    assert_eq!(session.stats().reports, 1);
}

#[test]
fn a_goodbye_ends_the_session_only_from_its_reporter() {
    let table = table();
    let session = Session::new();
    let _reg = table.register(IP, (5000, 5001), 0xAA, &session).unwrap();
    // Before any report the client is not known: nothing ends.
    assert_eq!(table.take_rtcp(IP, 5001, &[Packet::Bye { sources: vec![7] }]), Taken::Foreign);
    assert!(!session.bye.is_cancelled());
    assert_eq!(table.take_rtcp(IP, 5001, &report(7, 0xAA)), Taken::Report);
    assert_eq!(table.take_rtcp(IP, 5001, &[Packet::Bye { sources: vec![9] }]), Taken::Foreign);
    assert!(!session.bye.is_cancelled());
    assert_eq!(table.take_rtcp(IP, 5001, &[Packet::Bye { sources: vec![9, 7] }]), Taken::Goodbye);
    assert!(session.bye.is_cancelled());
}

#[test]
fn two_sessions_never_share_a_port() {
    let table = table();
    let (a, b) = (Session::new(), Session::new());
    let first = table.register(IP, (5000, 5001), 1, &a).unwrap();
    for ports in [(5000, 5001), (5000, 6001), (6000, 5001), (5001, 5002), (4999, 5000)] {
        assert_eq!(table.register(IP, ports, 2, &b).unwrap_err(), Refused::InUse, "{ports:?}");
    }
    // The same ports behind another address are another client's.
    let second = table.register(OTHER, (5000, 5001), 2, &b).unwrap();
    assert_eq!(table.len(), 2);
    drop(first);
    assert_eq!(table.len(), 1);
    assert!(table.rtp_target(IP, 5000).is_none());
    let again = table.register(IP, (5000, 5001), 3, &a).unwrap();
    drop((second, again));
    assert_eq!(table.len(), 0);
}

#[test]
fn the_table_is_bounded() {
    let table = table();
    let session = Session::new();
    let mut held = Vec::new();
    // Distinct addresses: one port pair each.
    for n in 0..MAX_REGISTERED {
        let ip = IpAddr::V4(Ipv4Addr::from(0x0a00_0000u32 + n as u32));
        held.push(table.register(ip, (5000, 5001), 1, &session).unwrap());
    }
    assert_eq!(table.register(IP, (5000, 5001), 1, &session).unwrap_err(), Refused::Full);
    drop(held);
    assert!(table.register(IP, (5000, 5001), 1, &session).is_ok());
}
