//! The rate of the routes that end something (`restart` and `kick`, F21C1;
//! the sessions' `kick` of F21C2 shares it): at most [`PER_SECOND`] a second
//! from one address, so that a credential holder (or a script stuck in a
//! loop) cannot turn a stream into a flicker. The `429` answer says so; a
//! caller that stays under the rate never sees it.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Calls one address may make in a window.
pub(crate) const PER_SECOND: u32 = 30;
/// Addresses counted at once; a flood from more than this many in a single
/// second is refused for the addresses that arrive after the table is full
/// (the others are counted exactly).
const MAX_ADDRESSES: usize = 4096;
const WINDOW: Duration = Duration::from_secs(1);

#[derive(Debug)]
struct Window {
    started: Instant,
    counts: HashMap<IpAddr, u32>,
}

/// Fixed windows of one second, one counter per address (an IPv6 /64 as one,
/// like every per-address limit of the server: the caller groups it first).
#[derive(Debug)]
pub(crate) struct Kicks {
    window: Mutex<Window>,
}

impl Kicks {
    pub(crate) fn new() -> Self {
        Self { window: Mutex::new(Window { started: Instant::now(), counts: HashMap::new() }) }
    }

    /// Whether `address` may end something at `now`; counts the call when it
    /// may.
    pub(crate) fn allow(&self, address: IpAddr, now: Instant) -> bool {
        let mut window = self.window.lock().unwrap_or_else(PoisonError::into_inner);
        if now.saturating_duration_since(window.started) >= WINDOW {
            window.started = now;
            window.counts.clear();
        }
        let known = window.counts.contains_key(&address);
        if !known && window.counts.len() >= MAX_ADDRESSES {
            return false;
        }
        let count = window.counts.entry(address).or_insert(0);
        if *count >= PER_SECOND {
            return false;
        }
        *count += 1;
        true
    }
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use super::*;

    fn address(n: u8) -> IpAddr {
        IpAddr::V4(Ipv4Addr::new(10, 0, 0, n))
    }

    #[test]
    fn thirty_a_second_per_address_then_a_refusal_until_the_next_second() {
        let kicks = Kicks::new();
        let start = Instant::now();
        for _ in 0..PER_SECOND {
            assert!(kicks.allow(address(1), start));
        }
        assert!(!kicks.allow(address(1), start), "the 31st in the same second");
        assert!(kicks.allow(address(2), start), "another address has its own count");
        assert!(kicks.allow(address(1), start + Duration::from_millis(1001)), "a new second");
    }

    #[test]
    fn a_full_table_refuses_new_addresses_and_keeps_counting_the_known() {
        let kicks = Kicks::new();
        let start = Instant::now();
        for n in 0..MAX_ADDRESSES {
            let octets = u32::try_from(n).unwrap().to_be_bytes();
            assert!(kicks.allow(IpAddr::V4(Ipv4Addr::from(octets)), start));
        }
        assert!(!kicks.allow(address(250), start), "the table is full");
        assert!(kicks.allow(IpAddr::V4(Ipv4Addr::from(0u32.to_be_bytes())), start), "a known address still counts");
    }
}
