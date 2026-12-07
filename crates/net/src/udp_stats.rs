//! What a UDP listener counts, readable while it runs.

use std::sync::atomic::{AtomicU64, Ordering};

/// The counters of one listener, shared with whoever reports them
/// ([`crate::UdpListener::counters`]). Each only grows.
#[derive(Debug, Default)]
pub struct UdpCounters {
    datagrams: AtomicU64,
    bytes: AtomicU64,
    filtered: AtomicU64,
    oversized: AtomicU64,
    empty: AtomicU64,
    errors: AtomicU64,
}

/// A reading of [`UdpCounters`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct UdpStats {
    /// Datagrams handed to the reader.
    pub datagrams: u64,
    /// Their bytes.
    pub bytes: u64,
    /// Datagrams from a sender other than the `source` the listener was
    /// given: dropped.
    pub filtered: u64,
    /// Datagrams that filled the 65536-byte buffer (possibly cut) or that the
    /// system refused as too long for it: dropped.
    pub oversized: u64,
    /// Zero-length datagrams: skipped.
    pub empty: u64,
    /// Receive errors the listener went on after (a connection reset a
    /// system reports for an earlier ICMP error).
    pub errors: u64,
}

impl UdpCounters {
    /// What the counters read now.
    pub fn snapshot(&self) -> UdpStats {
        UdpStats {
            datagrams: self.datagrams.load(Ordering::Relaxed),
            bytes: self.bytes.load(Ordering::Relaxed),
            filtered: self.filtered.load(Ordering::Relaxed),
            oversized: self.oversized.load(Ordering::Relaxed),
            empty: self.empty.load(Ordering::Relaxed),
            errors: self.errors.load(Ordering::Relaxed),
        }
    }

    pub(crate) fn delivered(&self, bytes: usize) {
        self.datagrams.fetch_add(1, Ordering::Relaxed);
        self.bytes.fetch_add(u64::try_from(bytes).unwrap_or(u64::MAX), Ordering::Relaxed);
    }

    pub(crate) fn filtered(&self) {
        self.filtered.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn oversized(&self) {
        self.oversized.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn empty(&self) {
        self.empty.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn error(&self) {
        self.errors.fetch_add(1, Ordering::Relaxed);
    }
}
