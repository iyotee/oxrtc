//! The listener's counters since its start, for the metrics page (SRV8).

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// What is counted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Counter {
    /// Connections taken.
    Accepted,
    /// Turned away: the listener was full.
    RefusedFull,
    /// Turned away: the address held its share.
    RefusedPerAddress,
    /// `connect` commands answered.
    Connected,
    /// Bytes read.
    InboundBytes,
    /// Bytes written.
    OutboundBytes,
    /// Ended: the peer closed, or its socket failed.
    PeerClosed,
    /// Ended: the handshake was not one.
    HandshakeFailed,
    /// Ended: the handshake took too long.
    HandshakeTimeout,
    /// Ended: no `publish` and no `play` in time.
    SetupTimeout,
    /// Ended: a write took too long.
    WriteTimeout,
    /// Ended: the peer broke the protocol.
    Protocol,
    /// Ended: more commands than a client has reason to send.
    TooManyCommands,
    /// Ended: its `publish` or `play` was turned down.
    Refused,
    /// Ended: by [`super::ConnRegistry::kick`].
    Kicked,
    /// Ended: the listener stopped.
    Shutdown,
}

impl Counter {
    /// Every counter, in order.
    pub const ALL: [Self; 16] = [
        Self::Accepted,
        Self::RefusedFull,
        Self::RefusedPerAddress,
        Self::Connected,
        Self::InboundBytes,
        Self::OutboundBytes,
        Self::PeerClosed,
        Self::HandshakeFailed,
        Self::HandshakeTimeout,
        Self::SetupTimeout,
        Self::WriteTimeout,
        Self::Protocol,
        Self::TooManyCommands,
        Self::Refused,
        Self::Kicked,
        Self::Shutdown,
    ];
}

/// The counters; a clone reads and writes the same ones.
#[derive(Clone, Debug, Default)]
pub struct RtmpStats {
    values: Arc<[AtomicU64; Counter::ALL.len()]>,
}

impl RtmpStats {
    pub(super) fn add(&self, counter: Counter, n: u64) {
        if let Some(value) = self.values.get(counter as usize) {
            value.fetch_add(n, Ordering::Relaxed);
        }
    }

    /// The value of `counter`.
    #[must_use]
    pub fn get(&self, counter: Counter) -> u64 {
        self.values.get(counter as usize).map_or(0, |value| value.load(Ordering::Relaxed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_counter_has_a_place_of_its_own() {
        let stats = RtmpStats::default();
        for (i, counter) in Counter::ALL.into_iter().enumerate() {
            assert_eq!(counter as usize, i);
            stats.add(counter, i as u64 + 1);
        }
        for (i, counter) in Counter::ALL.into_iter().enumerate() {
            assert_eq!(stats.get(counter), i as u64 + 1);
        }
    }
}
