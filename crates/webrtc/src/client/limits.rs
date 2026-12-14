//! The count of pulled sessions: at most `webrtc.max_pull_sessions` (16,
//! F28's number; go2rtc and MediaMTX cap nothing), a place taken before a
//! socket is bound and given back when the session handle is dropped, never
//! after a sweep.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use oxrtc_core::PeerError;

/// The places of one connector.
#[derive(Debug)]
pub(crate) struct Slots {
    max: usize,
    live: AtomicUsize,
}

impl Slots {
    pub(crate) fn new(max: usize) -> Arc<Self> {
        Arc::new(Self { max, live: AtomicUsize::new(0) })
    }

    /// Takes one place, or says which key is the limit.
    pub(crate) fn reserve(self: &Arc<Self>) -> Result<Slot, PeerError> {
        let taken = self.live.try_update(Ordering::SeqCst, Ordering::SeqCst, |n| (n < self.max).then_some(n + 1));
        if taken.is_err() {
            return Err(PeerError::Busy(format!(
                "{} pulled WebRTC sessions are open, the most webrtc.max_pull_sessions allows",
                self.max
            )));
        }
        Ok(Slot(self.clone()))
    }

    /// The most places there are.
    pub(crate) fn max(&self) -> usize {
        self.max
    }

    /// Places in use now.
    pub(crate) fn live(&self) -> usize {
        self.live.load(Ordering::SeqCst)
    }
}

/// One place; it is given back when this is dropped.
#[derive(Debug)]
pub(crate) struct Slot(Arc<Slots>);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.live.fetch_sub(1, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_place_is_taken_the_next_refused_and_a_dropped_one_given_back() {
        let slots = Slots::new(2);
        let first = slots.reserve().unwrap();
        let _second = slots.reserve().unwrap();
        let Err(PeerError::Busy(why)) = slots.reserve() else { panic!("a third must be refused") };
        assert!(why.contains("webrtc.max_pull_sessions") && why.contains('2'), "{why}");
        drop(first);
        assert_eq!(slots.live(), 1);
        slots.reserve().unwrap();
    }

    #[test]
    fn a_connector_of_no_places_refuses_everything() {
        assert!(matches!(Slots::new(0).reserve(), Err(PeerError::Busy(_))));
    }
}
