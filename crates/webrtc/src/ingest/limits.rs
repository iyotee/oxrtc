//! What a publisher costs, counted apart from the viewers: a flood of offers
//! from publishers must not take the places of the people watching, and a
//! flood of viewers must not take a camera's.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use oxrtc_core::{PerIpLimit, PerIpPermit};
use std::net::IpAddr;

/// Default [`PublishConfig::max_publishers`]: a house has a dozen cameras at
/// most, and MediaMTX caps nothing (measured: it takes publishers until its
/// own memory is gone); every one is a DTLS session and a decoder-free relay.
pub const DEFAULT_MAX_PUBLISHERS: usize = 16;

/// Default [`PublishConfig::max_publishers_per_ip`]: half the total.
pub const DEFAULT_MAX_PUBLISHERS_PER_IP: usize = 8;

/// Default [`PublishConfig::max_mbps`]: a publisher sends at most this many
/// megabits a second; what is beyond is dropped and counted. A 4K camera at
/// 25 Mbit/s and its sound is far under it.
pub const DEFAULT_PUBLISH_MAX_MBPS: u32 = 60;

/// How long a publisher may stay over its rate before its session ends.
pub const OVER_RATE_GRACE: Duration = Duration::from_secs(5);

/// The settings of the publishers' side of WebRTC (`webrtc:` in the
/// configuration).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishConfig {
    /// `webrtc.max_publishers`: publishers at once (their own count: viewers
    /// have `max_sessions`).
    pub max_publishers: usize,
    /// `webrtc.max_publishers_per_ip`: publishers at once from one address
    /// (an IPv6 caller counts for its `/64`; loopback is not exempt).
    pub max_publishers_per_ip: usize,
    /// `webrtc.publish_max_mbps`: megabits a second one publisher may send;
    /// 0 for no limit.
    pub max_mbps: u32,
    /// `webrtc.track_gather_timeout_ms`: how long the track list waits for
    /// the other lines once the first is ready (MediaMTX's
    /// `webrtcTrackGatherTimeout`, 2 s: a camera needs its keyframe).
    pub track_gather_timeout: Duration,
    /// `webrtc.handshake_timeout_ms`: ICE and DTLS must be up within this
    /// (MediaMTX's `webrtcHandshakeTimeout`, 10 s).
    pub handshake_timeout: Duration,
}

impl Default for PublishConfig {
    fn default() -> Self {
        Self {
            max_publishers: DEFAULT_MAX_PUBLISHERS,
            max_publishers_per_ip: DEFAULT_MAX_PUBLISHERS_PER_IP,
            max_mbps: DEFAULT_PUBLISH_MAX_MBPS,
            track_gather_timeout: Duration::from_millis(3000),
            handshake_timeout: Duration::from_millis(10_000),
        }
    }
}

/// The places of the publishers of one server.
pub(crate) struct Publishers {
    max: usize,
    live: Arc<AtomicUsize>,
    per_ip: PerIpLimit,
}

/// One publisher's place, in the total and in its address's count; given
/// back when it is dropped.
pub(crate) struct Place {
    live: Arc<AtomicUsize>,
    _address: PerIpPermit,
}

impl Drop for Place {
    fn drop(&mut self) {
        self.live.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Publishers {
    pub(crate) fn new(max: usize, max_per_ip: usize) -> Self {
        Self { max, live: Arc::new(AtomicUsize::new(0)), per_ip: PerIpLimit::new(max_per_ip) }
    }

    /// A place for a publisher at `address`, or the reason there is none.
    pub(crate) fn reserve(&self, address: IpAddr) -> Result<Place, &'static str> {
        let total = self.live.try_update(Ordering::SeqCst, Ordering::SeqCst, |n| (n < self.max).then_some(n + 1));
        if total.is_err() {
            return Err("webrtc.max_publishers");
        }
        match self.per_ip.try_acquire(address) {
            Some(permit) => Ok(Place { live: self.live.clone(), _address: permit }),
            None => {
                self.live.fetch_sub(1, Ordering::SeqCst);
                Err("webrtc.max_publishers_per_ip")
            }
        }
    }

    /// Publishers now.
    pub(crate) fn live(&self) -> usize {
        self.live.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_total_and_each_address_are_bounded_and_a_dropped_place_is_given_back() {
        let publishers = Publishers::new(3, 2);
        let a: IpAddr = "192.0.2.1".parse().unwrap();
        let b: IpAddr = "192.0.2.2".parse().unwrap();
        let first = publishers.reserve(a).unwrap();
        let _second = publishers.reserve(a).unwrap();
        assert_eq!(publishers.reserve(a).err(), Some("webrtc.max_publishers_per_ip"));
        let _third = publishers.reserve(b).unwrap();
        assert_eq!(publishers.reserve(b).err(), Some("webrtc.max_publishers"));
        assert_eq!(publishers.live(), 3, "a refusal holds nothing");
        drop(first);
        assert_eq!(publishers.live(), 2);
        publishers.reserve(a).unwrap();
    }

    #[test]
    fn the_defaults_are_the_documented_ones() {
        let config = PublishConfig::default();
        assert_eq!((config.max_publishers, config.max_publishers_per_ip, config.max_mbps), (16, 8, 60));
        assert_eq!(config.track_gather_timeout, Duration::from_millis(3000));
        assert_eq!(config.handshake_timeout, Duration::from_millis(10_000));
    }

    proptest::proptest! {
        /// Any order of publishers arriving from four addresses and going away
        /// (a disconnect, a timeout and a `DELETE` all drop the place): never
        /// more than a bound at any instant, none once all have gone.
        #[test]
        fn no_order_of_arrivals_and_ends_passes_a_bound_or_leaves_a_place(
            max in 1usize..6,
            per_ip in 1usize..4,
            steps in proptest::collection::vec((0u8..4, proptest::bool::ANY, 0usize..16), 0..200),
        ) {
            let publishers = Publishers::new(max, per_ip);
            let mut held: Vec<(u8, Place)> = Vec::new();
            for (address, arrives, leaves) in steps {
                if arrives {
                    let ip = IpAddr::from([192, 0, 2, address]);
                    let same = held.iter().filter(|(a, _)| *a == address).count();
                    let full = held.len() >= max;
                    match publishers.reserve(ip) {
                        Ok(place) => {
                            proptest::prop_assert!(!full && same < per_ip);
                            held.push((address, place));
                        }
                        Err(key) => proptest::prop_assert_eq!(
                            key,
                            if full { "webrtc.max_publishers" } else { "webrtc.max_publishers_per_ip" }
                        ),
                    }
                } else if !held.is_empty() {
                    held.swap_remove(leaves % held.len());
                }
                proptest::prop_assert_eq!(publishers.live(), held.len());
            }
            held.clear();
            proptest::prop_assert_eq!(publishers.live(), 0);
        }
    }
}
