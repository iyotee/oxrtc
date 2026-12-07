//! Who a stream at `max_consumers_per_stream` lets go for a newcomer (X01). First a consumer whose peer was
//! never heard from ([`Unheard`]), then a reader of the address that holds the most places
//! ([`crate::ConsumerTag::evictable`]). A consumer let go ends on [`crate::Subscription::eviction`].

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::time::Instant;

use crate::stream::{ConsumerEntry, ConsumerTag};

#[derive(Debug, Clone, Copy)]
enum Peer {
    /// Its consumer is still being answered: nothing to wait for yet.
    Answering,
    /// Answered, and nothing has come from it since.
    Waiting(Instant),
    Heard,
}

/// A consumer whose peer has to be heard from (a WebRTC viewer: an offer is answered before a packet of its
/// viewer arrives, and a flood of offers never sends one). While it is waited for, and once that has lasted
/// `min_age`, a full stream may give its place to any newcomer; a peer that was heard is never let go for this.
/// Clones share one state: the consumer's tag holds one, whoever hears the peer another.
#[derive(Debug, Clone)]
pub struct Unheard {
    peer: Arc<Mutex<Peer>>,
    min_age: Duration,
}

impl PartialEq for Unheard {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.peer, &other.peer)
    }
}

impl Eq for Unheard {}

impl Unheard {
    /// For a consumer not yet answered; its place may be given away `min_age` after [`Self::waiting`].
    pub fn new(min_age: Duration) -> Self {
        Self { peer: Arc::new(Mutex::new(Peer::Answering)), min_age }
    }

    fn lock(&self) -> MutexGuard<'_, Peer> {
        self.peer.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The consumer was answered: its peer is waited for from now.
    pub fn waiting(&self) {
        let mut peer = self.lock();
        if matches!(*peer, Peer::Answering) {
            *peer = Peer::Waiting(Instant::now());
        }
    }

    /// Its peer was heard.
    pub fn heard(&self) {
        *self.lock() = Peer::Heard;
    }

    /// Since when it has been waited for, once that is long enough for its place to be given away.
    fn overdue(&self) -> Option<Instant> {
        match *self.lock() {
            Peer::Waiting(since) if since.elapsed() >= self.min_age => Some(since),
            _ => None,
        }
    }
}

/// The address of a consumer's `remote` ("ip:port" or "[ip]:port"), without its port.
fn host_of(remote: &str) -> String {
    remote.parse::<std::net::SocketAddr>().map_or_else(|_| remote.to_owned(), |addr| addr.ip().to_string())
}

/// The consumer waited for the longest among those that may be given away. A talk line is not counted against
/// the stream's cap and is never taken.
fn longest_unheard(consumers: &[ConsumerEntry]) -> Option<usize> {
    consumers
        .iter()
        .enumerate()
        .filter(|(_, c)| c.talk.is_none())
        .filter_map(|(index, c)| c.tag.unheard.as_ref()?.overdue().map(|since| (since, index)))
        .min()
        .map(|(_, index)| index)
}

/// The oldest evictable consumer of the address that holds the most consumers of the stream, when that address
/// holds more than the newcomer's will (the newcomer counted).
fn of_the_heaviest(consumers: &[ConsumerEntry], newcomer: &ConsumerTag) -> Option<usize> {
    let mut per_host: HashMap<String, usize> = HashMap::new();
    for consumer in consumers {
        if let Some(remote) = &consumer.tag.remote {
            *per_host.entry(host_of(remote)).or_default() += 1;
        }
    }
    let held = |host: &String| per_host.get(host).copied().unwrap_or(0);
    let mine = newcomer.remote.as_deref().map_or(0, |remote| held(&host_of(remote)));
    let host = consumers
        .iter()
        .filter(|c| c.tag.evictable)
        .filter_map(|c| c.tag.remote.as_deref().map(host_of))
        .max_by(|a, b| held(a).cmp(&held(b)).then_with(|| a.cmp(b)))?;
    if held(&host) <= mine + 1 {
        return None;
    }
    consumers
        .iter()
        .position(|c| c.tag.evictable && c.tag.remote.as_deref().map(host_of).as_deref() == Some(host.as_str()))
}

/// Lets one consumer go for `newcomer`. False when there is none to let go: the stream is full for it.
pub(crate) fn let_one_go(consumers: &mut Vec<ConsumerEntry>, newcomer: &ConsumerTag) -> bool {
    let Some(index) = longest_unheard(consumers).or_else(|| of_the_heaviest(consumers, newcomer)) else {
        return false;
    };
    consumers.remove(index).evict.cancel();
    true
}
