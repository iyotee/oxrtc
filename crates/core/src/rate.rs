//! Rate limits: the token bucket, and one bucket per client address.

use std::collections::HashMap;
use std::net::IpAddr;

use tokio::time::Instant;

use crate::per_ip::group;

/// A token bucket: `rate` tokens a second, `burst` at most.
#[derive(Debug)]
pub struct TokenBucket {
    rate: f64,
    burst: f64,
    tokens: f64,
    at: Instant,
}

impl TokenBucket {
    /// A full bucket.
    #[must_use]
    pub fn new(rate_per_second: u32, burst: u32, now: Instant) -> Self {
        let burst = f64::from(burst.max(1));
        Self { rate: f64::from(rate_per_second.max(1)), burst, tokens: burst, at: now }
    }

    fn refill(&mut self, now: Instant) {
        let elapsed = now.saturating_duration_since(self.at).as_secs_f64();
        self.at = now;
        self.tokens = (self.tokens + elapsed * self.rate).min(self.burst);
    }

    /// Takes one token if there is one.
    pub fn take(&mut self, now: Instant) -> bool {
        self.refill(now);
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }

    /// Whether the bucket holds all it can at `now`: forgetting it changes
    /// nothing.
    fn is_full(&mut self, now: Instant) -> bool {
        self.refill(now);
        self.tokens >= self.burst
    }
}

/// One [`TokenBucket`] per client address (an IPv6 `/64` as one, as every
/// per-address limit of the server, [`group`]), in a table of a bounded size.
/// A peer with no address (a caller in this process) is one group.
#[derive(Debug)]
pub struct PerAddressRate {
    rate_per_second: u32,
    burst: u32,
    most: usize,
    buckets: HashMap<IpAddr, TokenBucket>,
}

impl PerAddressRate {
    /// `rate_per_second` and `burst` for each address, `most` addresses
    /// remembered.
    #[must_use]
    pub fn new(rate_per_second: u32, burst: u32, most: usize) -> Self {
        Self { rate_per_second, burst, most, buckets: HashMap::new() }
    }

    /// Takes one token of `peer`'s bucket if there is one. When the table is
    /// full of addresses that all used theirs lately, a new address is
    /// refused: the table never grows past its size.
    pub fn take(&mut self, peer: Option<IpAddr>, now: Instant) -> bool {
        let key = group(peer.unwrap_or(IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED)));
        if !self.buckets.contains_key(&key) && self.buckets.len() >= self.most {
            self.buckets.retain(|_, bucket| !bucket.is_full(now));
            if self.buckets.len() >= self.most {
                return false;
            }
        }
        let (rate, burst) = (self.rate_per_second, self.burst);
        self.buckets.entry(key).or_insert_with(|| TokenBucket::new(rate, burst, now)).take(now)
    }

    /// How many addresses are remembered.
    #[must_use]
    pub fn len(&self) -> usize {
        self.buckets.len()
    }

    /// Whether no address is remembered.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.buckets.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;
    use std::time::Duration;

    use super::*;

    fn peer(last: u8) -> Option<IpAddr> {
        Some(IpAddr::V4(Ipv4Addr::new(192, 0, 2, last)))
    }

    #[tokio::test(start_paused = true)]
    async fn each_address_has_its_burst_and_refills_at_the_rate() {
        let mut rate = PerAddressRate::new(20, 40, 16);
        let now = Instant::now();
        assert_eq!((0..100).filter(|_| rate.take(peer(1), now)).count(), 40);
        assert!(rate.take(peer(2), now), "another address has its own bucket");
        let later = now + Duration::from_millis(500);
        assert_eq!((0..100).filter(|_| rate.take(peer(1), later)).count(), 10);
    }

    #[tokio::test(start_paused = true)]
    async fn the_table_of_addresses_is_bounded() {
        let mut rate = PerAddressRate::new(1, 2, 3);
        let now = Instant::now();
        for last in 0..3 {
            assert!(rate.take(peer(last), now));
        }
        assert!(!rate.take(peer(9), now), "full of addresses with tokens spent");
        assert_eq!(rate.len(), 3);
        // Once their buckets are full again, forgetting them changes nothing.
        assert!(rate.take(peer(9), now + Duration::from_secs(2)));
        assert_eq!(rate.len(), 1);
    }
}
