//! The table of half-open tunnels: joining, the bounds, expiry.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::{Duration, Instant};

use super::*;

const A: IpAddr = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1));
const B: IpAddr = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 2));

fn offer(table: &mut TunnelTable<u32>, cookie: &str, half: Half, from: IpAddr, v: u32, now: Instant) -> String {
    match table.offer(cookie, half, from, v, now) {
        Ok(Offer::Waiting) => "waiting".into(),
        Ok(Offer::Joined { get, post }) => format!("joined {get} {post}"),
        Err((error, value)) => {
            assert_eq!(value, v, "the value is handed back");
            format!("{error:?}")
        }
    }
}

#[test]
fn either_half_may_come_first() {
    let mut table = TunnelTable::new(TableLimits::default());
    let now = Instant::now();
    assert_eq!(offer(&mut table, "a", Half::Get, A, 1, now), "waiting");
    assert_eq!(offer(&mut table, "a", Half::Post, A, 2, now), "joined 1 2");
    assert_eq!(offer(&mut table, "b", Half::Post, A, 3, now), "waiting");
    assert_eq!(offer(&mut table, "b", Half::Get, A, 4, now), "joined 4 3");
    assert!(table.is_empty());
    // A mapped IPv4 address is the address.
    let mapped = IpAddr::V6(Ipv4Addr::new(10, 0, 0, 1).to_ipv6_mapped());
    assert_eq!(offer(&mut table, "c", Half::Get, A, 5, now), "waiting");
    assert_eq!(offer(&mut table, "c", Half::Post, mapped, 6, now), "joined 5 6");
}

#[test]
fn a_cookie_is_not_taken_over() {
    let mut table = TunnelTable::new(TableLimits::default());
    let now = Instant::now();
    assert_eq!(offer(&mut table, "a", Half::Get, A, 1, now), "waiting");
    assert_eq!(offer(&mut table, "a", Half::Get, A, 2, now), "Duplicate");
    assert_eq!(offer(&mut table, "a", Half::Post, B, 3, now), "OtherAddress");
    assert_eq!(offer(&mut table, "a", Half::Post, IpAddr::V6(Ipv6Addr::LOCALHOST), 4, now), "OtherAddress");
    assert_eq!(offer(&mut table, "a", Half::Post, A, 5, now), "joined 1 5");
}

#[test]
fn the_table_is_bounded_in_all_and_per_address() {
    let mut table = TunnelTable::new(TableLimits::default());
    let now = Instant::now();
    for n in 0..8 {
        assert_eq!(offer(&mut table, &n.to_string(), Half::Get, A, n, now), "waiting");
    }
    assert_eq!(offer(&mut table, "ninth", Half::Get, A, 9, now), "AddressFull");
    // Joining needs no place.
    assert_eq!(offer(&mut table, "0", Half::Post, A, 100, now), "joined 0 100");
    for n in 0..249u32 {
        let from = IpAddr::V4(Ipv4Addr::from(0x0B00_0000 + n));
        assert_eq!(offer(&mut table, &format!("x{n}"), Half::Get, from, n, now), "waiting", "{n}");
    }
    assert_eq!(table.len(), 256);
    assert_eq!(offer(&mut table, "last", Half::Get, B, 1, now), "Full");
    assert_eq!(offer(&mut table, "x1", Half::Post, IpAddr::V4(Ipv4Addr::from(0x0B00_0001)), 7, now), "joined 1 7");
}

#[test]
fn a_half_that_waits_too_long_is_dropped() {
    let mut table = TunnelTable::new(TableLimits::default());
    let start = Instant::now();
    let later = |s| start + Duration::from_secs(s);
    assert_eq!(offer(&mut table, "a", Half::Get, A, 1, start), "waiting");
    assert_eq!(offer(&mut table, "b", Half::Get, A, 2, later(3)), "waiting");
    assert_eq!(table.next_expiry(), Some(later(10)));
    assert_eq!(table.expire(later(9)), 0);
    assert_eq!(table.expire(later(10)), 1);
    assert_eq!(table.next_expiry(), Some(later(13)));
    // Its POST, too late, starts waiting on its own.
    assert_eq!(offer(&mut table, "a", Half::Post, A, 3, later(11)), "waiting");
    assert_eq!(table.len(), 2);
    assert_eq!(table.expire(later(60)), 2);
    assert_eq!(table.next_expiry(), None);
}

#[test]
fn a_connection_that_ends_leaves_the_table() {
    let mut table = TunnelTable::new(TableLimits::default());
    let now = Instant::now();
    assert_eq!(offer(&mut table, "a", Half::Get, A, 1, now), "waiting");
    assert_eq!(table.remove("a", Half::Post), None);
    assert_eq!(table.remove("a", Half::Get), Some(1));
    assert_eq!(table.remove("a", Half::Get), None);
}
