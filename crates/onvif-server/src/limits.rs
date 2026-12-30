//! The bounds of the device endpoint (F18 OVC3) and the limiter of failed
//! authentications. Every bound has a test that hits it.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Mutex, MutexGuard, PoisonError};

use oxrtc_onvif::xml;

/// The bounds the device endpoint runs with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// The largest request body (go2rtc has no limit: a 2 MiB body is
    /// accepted, measured on 1.9.15).
    pub max_body: usize,
    /// The XML bounds the body is read under.
    pub xml: xml::Limits,
    /// Failed authentications from one address group in
    /// [`Limits::failure_window_secs`] before it is refused.
    pub max_failures: u32,
    /// The window failures are counted in.
    pub failure_window_secs: i64,
    /// How long an address group that reached [`Limits::max_failures`] is
    /// answered `429`.
    pub block_secs: i64,
    /// Address groups remembered by the failure limiter.
    pub max_addresses: usize,
    /// Server nonces of HTTP Digest remembered.
    pub max_digest_nonces: usize,
    /// Server nonces one address group holds at once.
    pub max_digest_nonces_per_address: usize,
    /// How long a server nonce is good for.
    pub digest_nonce_secs: i64,
}

impl Limits {
    /// The values of PLAN-F18-ONVIF.md section 3: a 64 KiB body, 10 failures
    /// per address in 60 s then `429` for 60 s, 4096 addresses, 4096 digest
    /// nonces aged 300 s.
    pub const DEFAULT: Limits = Limits {
        max_body: 64 * 1024,
        xml: xml::Limits::DEFAULT,
        max_failures: 10,
        failure_window_secs: 60,
        block_secs: 60,
        max_addresses: 4096,
        max_digest_nonces: 4096,
        max_digest_nonces_per_address: 256,
        digest_nonce_secs: 300,
    };
}

impl Default for Limits {
    fn default() -> Self {
        Self::DEFAULT
    }
}

#[derive(Debug, Clone, Copy)]
struct Entry {
    first: i64,
    count: u32,
    blocked_until: i64,
}

/// Failed authentications per address group: `max_failures` in the window
/// block the group for `block_secs`. A bounded table; an IPv6 peer is counted
/// by its /64, as every per-address limit of the server is.
#[derive(Debug)]
pub struct FailureLimiter {
    max_failures: u32,
    window: i64,
    block: i64,
    max_addresses: usize,
    table: Mutex<HashMap<IpAddr, Entry>>,
}

impl FailureLimiter {
    /// A limiter with the bounds of `limits`.
    pub fn new(limits: &Limits) -> Self {
        Self {
            max_failures: limits.max_failures.max(1),
            window: limits.failure_window_secs.max(1),
            block: limits.block_secs.max(1),
            max_addresses: limits.max_addresses.max(1),
            table: Mutex::new(HashMap::new()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<IpAddr, Entry>> {
        self.table.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn group(peer: Option<IpAddr>) -> IpAddr {
        peer.map_or(IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED), oxrtc_core::per_ip::group)
    }

    /// `Ok` when `peer` may be checked now; else the seconds until it may.
    pub fn check(&self, peer: Option<IpAddr>, now: i64) -> Result<(), u64> {
        let group = Self::group(peer);
        let mut table = self.lock();
        match table.get(&group) {
            Some(e) if e.blocked_until > now => Err(u64::try_from(e.blocked_until - now).unwrap_or(1).max(1)),
            Some(e) if now - e.first >= self.window && e.blocked_until <= now => {
                table.remove(&group);
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// Counts one failed authentication from `peer`; whether it is blocked now.
    pub fn failed(&self, peer: Option<IpAddr>, now: i64) -> bool {
        let group = Self::group(peer);
        let mut table = self.lock();
        if !table.contains_key(&group) && table.len() >= self.max_addresses {
            let window = self.window;
            table.retain(|_, e| e.blocked_until > now || now - e.first < window);
            if table.len() >= self.max_addresses {
                // Still full of live entries: make room by forgetting the
                // oldest window that is not a block in force.
                let oldest =
                    table.iter().filter(|(_, e)| e.blocked_until <= now).min_by_key(|(_, e)| e.first).map(|(g, _)| *g);
                match oldest {
                    Some(g) => {
                        table.remove(&g);
                    }
                    // Every slot is a block in force: this address cannot be
                    // remembered; the blocks hold.
                    None => return false,
                }
            }
        }
        let e = table.entry(group).or_insert(Entry { first: now, count: 0, blocked_until: 0 });
        if now - e.first >= self.window && e.blocked_until <= now {
            *e = Entry { first: now, count: 0, blocked_until: 0 };
        }
        e.count = e.count.saturating_add(1);
        if e.count >= self.max_failures {
            e.blocked_until = now + self.block;
        }
        e.blocked_until > now
    }

    /// A successful authentication from `peer`: its failures are forgotten.
    pub fn succeeded(&self, peer: Option<IpAddr>) {
        let group = Self::group(peer);
        let mut table = self.lock();
        if table.get(&group).is_some_and(|e| e.blocked_until == 0) {
            table.remove(&group);
        }
    }

    /// Address groups remembered now.
    pub fn len(&self) -> usize {
        self.lock().len()
    }

    /// Whether no address group is remembered.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use std::net::Ipv6Addr;

    use super::*;

    fn ip(last: u8) -> Option<IpAddr> {
        Some(IpAddr::from([192, 168, 1, last]))
    }

    #[test]
    fn the_tenth_failure_blocks_for_a_minute_then_the_address_is_let_in_again() {
        let l = FailureLimiter::new(&Limits::DEFAULT);
        for i in 0..9 {
            assert!(!l.failed(ip(1), 100 + i), "failure {i}");
            assert_eq!(l.check(ip(1), 100 + i), Ok(()));
        }
        assert!(l.failed(ip(1), 109));
        assert_eq!(l.check(ip(1), 110), Err(59));
        assert_eq!(l.check(ip(2), 110), Ok(()), "another address is not blocked");
        assert_eq!(l.check(ip(1), 168), Err(1));
        assert_eq!(l.check(ip(1), 169), Ok(()));
        assert!(!l.failed(ip(1), 171), "a fresh window starts at one failure");
    }

    #[test]
    fn failures_older_than_the_window_are_not_counted() {
        let l = FailureLimiter::new(&Limits::DEFAULT);
        for i in 0..9 {
            l.failed(ip(1), i);
        }
        assert!(!l.failed(ip(1), 61), "the window of the first nine ended");
        assert_eq!(l.check(ip(1), 62), Ok(()));
    }

    #[test]
    fn a_success_forgets_the_failures_but_not_a_block() {
        let l = FailureLimiter::new(&Limits::DEFAULT);
        for i in 0..5 {
            l.failed(ip(1), i);
        }
        l.succeeded(ip(1));
        assert!(l.is_empty());
        for i in 0..10 {
            l.failed(ip(1), 10 + i);
        }
        l.succeeded(ip(1));
        assert!(l.check(ip(1), 20).is_err(), "a block in force survives a success");
    }

    #[test]
    fn an_ipv6_peer_is_counted_by_its_prefix() {
        let l = FailureLimiter::new(&Limits::DEFAULT);
        let a = |last: u16| Some(IpAddr::V6(Ipv6Addr::new(0x2001, 0xdb8, 1, 2, 0, 0, 0, last)));
        for i in 0..10 {
            l.failed(a(i + 1), 0);
        }
        assert!(l.check(a(999), 1).is_err(), "the whole /64 is blocked");
        assert_eq!(l.len(), 1);
    }

    #[test]
    fn the_table_is_bounded_and_blocks_in_force_are_kept() {
        let limits = Limits { max_addresses: 4, ..Limits::DEFAULT };
        let l = FailureLimiter::new(&limits);
        for _ in 0..10 {
            l.failed(ip(1), 0);
        }
        for last in 2..40 {
            l.failed(ip(last), i64::from(last));
        }
        assert!(l.len() <= 4);
        assert!(l.check(ip(1), 5).is_err(), "the block of .1 was not evicted");
    }

    #[test]
    fn a_table_full_of_blocks_remembers_nobody_new() {
        let limits = Limits { max_addresses: 2, ..Limits::DEFAULT };
        let l = FailureLimiter::new(&limits);
        for last in 1..=2 {
            for _ in 0..10 {
                l.failed(ip(last), 0);
            }
        }
        assert!(!l.failed(ip(9), 1));
        assert_eq!(l.len(), 2);
    }
}
