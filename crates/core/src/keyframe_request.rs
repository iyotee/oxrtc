//! A consumer's request for a keyframe, carried to the source that can send
//! one (F29 WP2): a viewer that joined or lost a picture and whose group of
//! pictures cannot be replayed asks, through the stream, and a source whose
//! peer takes such a request (a pulled WebRTC session sends a `PLI`) forwards
//! it. A source that cannot (a camera over RTSP) simply never reads the
//! signal: the request costs a counter increment.
//!
//! The signal is a counter, not a queue: a hundred requests while the source
//! was busy are one request to it, so a storm of viewers cannot make the
//! source ask its peer a hundred times.

use tokio::sync::watch;

/// The producing side's end of the signal ([`crate::ProducerSink::keyframe_requests`]).
#[derive(Debug, Clone)]
pub struct KeyframeRequests {
    seen: watch::Receiver<u64>,
}

impl KeyframeRequests {
    /// Waits for a request made since the last one this handle returned (or
    /// since it was taken, the first time); `None` when the stream is gone.
    pub async fn next(&mut self) -> Option<()> {
        self.seen.changed().await.ok()
    }

    /// How many requests the stream has seen in all.
    pub fn count(&self) -> u64 {
        *self.seen.borrow()
    }
}

/// The consumers' end, held by the channel.
#[derive(Debug)]
pub(crate) struct KeyframeSignal {
    tx: watch::Sender<u64>,
}

impl Default for KeyframeSignal {
    fn default() -> Self {
        Self { tx: watch::channel(0).0 }
    }
}

impl KeyframeSignal {
    pub(crate) fn request(&self) {
        self.tx.send_modify(|count| *count = count.wrapping_add(1));
    }

    pub(crate) fn handle(&self) -> KeyframeRequests {
        let mut seen = self.tx.subscribe();
        seen.mark_unchanged();
        KeyframeRequests { seen }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn requests_made_while_busy_are_one_wake_up_and_all_are_counted() {
        let signal = KeyframeSignal::default();
        let mut requests = signal.handle();
        assert_eq!(requests.count(), 0);
        for _ in 0..100 {
            signal.request();
        }
        assert_eq!(requests.count(), 100);
        assert_eq!(requests.next().await, Some(()));
        let waiting = tokio::time::timeout(std::time::Duration::from_millis(50), requests.next()).await;
        assert!(waiting.is_err(), "the hundred requests were one wake-up");
        signal.request();
        assert_eq!(requests.next().await, Some(()));
    }

    #[tokio::test]
    async fn a_handle_taken_late_does_not_see_the_past_as_a_request() {
        let signal = KeyframeSignal::default();
        signal.request();
        let mut requests = signal.handle();
        assert!(tokio::time::timeout(std::time::Duration::from_millis(50), requests.next()).await.is_err());
    }
}
