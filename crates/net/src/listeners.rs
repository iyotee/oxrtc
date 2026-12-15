//! A counted, bounded registry of the listening sockets a server holds for
//! sources that wait for a sender (`sources.max_listeners`).
//!
//! A source that listens (`udp://`, `rtp://`, `srt://` in listener mode)
//! holds a socket for as long as it runs, whether or not anything sends: an
//! unbounded set of them would let a stream list (or an API client allowed to
//! set streams) bind every port of the host. Each one takes a slot first.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::udp::UdpError;

/// How many listening sockets a server holds at once unless
/// `sources.max_listeners` says otherwise.
pub const DEFAULT_MAX_LISTENERS: usize = 64;

/// The most `sources.max_listeners` takes.
pub const MAX_LISTENERS: usize = 1024;

/// The slots of the listening sockets. Cloning shares the count.
#[derive(Debug, Clone)]
pub struct ListenerRegistry {
    inner: Arc<Inner>,
}

#[derive(Debug)]
struct Inner {
    max: usize,
    used: AtomicUsize,
}

/// A slot of a [`ListenerRegistry`], given back when it is dropped.
#[derive(Debug)]
pub struct ListenerSlot {
    inner: Arc<Inner>,
}

impl ListenerRegistry {
    /// A registry of `max` slots (at most [`MAX_LISTENERS`]).
    pub fn new(max: usize) -> Self {
        Self { inner: Arc::new(Inner { max: max.min(MAX_LISTENERS), used: AtomicUsize::new(0) }) }
    }

    /// Takes a slot, or says the limit is reached.
    pub fn reserve(&self) -> Result<ListenerSlot, UdpError> {
        let max = self.inner.max;
        let mut used = self.inner.used.load(Ordering::Acquire);
        loop {
            if used >= max {
                return Err(UdpError::TooManyListeners { max });
            }
            match self.inner.used.compare_exchange_weak(
                used,
                used.saturating_add(1),
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return Ok(ListenerSlot { inner: Arc::clone(&self.inner) }),
                Err(now) => used = now,
            }
        }
    }

    /// Slots in use.
    pub fn in_use(&self) -> usize {
        self.inner.used.load(Ordering::Acquire)
    }

    /// The most slots there are.
    pub fn max(&self) -> usize {
        self.inner.max
    }
}

impl Default for ListenerRegistry {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_LISTENERS)
    }
}

impl Drop for ListenerSlot {
    fn drop(&mut self) {
        self.inner.used.fetch_sub(1, Ordering::AcqRel);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_limit_is_hit_and_a_dropped_slot_is_given_back() {
        let registry = ListenerRegistry::new(2);
        let a = registry.reserve().unwrap();
        let _b = registry.reserve().unwrap();
        assert_eq!(registry.in_use(), 2);
        assert!(matches!(registry.reserve(), Err(UdpError::TooManyListeners { max: 2 })));
        drop(a);
        assert_eq!(registry.in_use(), 1);
        let _c = registry.reserve().unwrap();
        assert_eq!(registry.in_use(), 2);
    }

    #[test]
    fn a_clone_shares_the_count_and_the_bound_is_capped() {
        let registry = ListenerRegistry::new(usize::MAX);
        assert_eq!(registry.max(), MAX_LISTENERS);
        let other = registry.clone();
        let _slot = other.reserve().unwrap();
        assert_eq!(registry.in_use(), 1);
        assert_eq!(ListenerRegistry::default().max(), DEFAULT_MAX_LISTENERS);
    }

    #[test]
    fn zero_slots_refuse_everything() {
        assert!(ListenerRegistry::new(0).reserve().is_err());
    }
}
