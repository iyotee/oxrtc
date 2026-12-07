//! Connections that have not said anything yet, and what a full listener does about them.
//!
//! A listener's total bound (`max_connections`) stops a flood from exhausting the host, and a flood of clients
//! that connect and say nothing still holds every slot of it for as long as a silent connection may live:
//! the client that follows, which would speak at once, waits or is refused. X01 measured it (an RTSP reader
//! refused while 2000 silent connections from sixteen addresses held the 256 slots; the per-address bound sees
//! sixteen addresses holding sixteen each).
//!
//! A [`SilentLedger`] lists, oldest first, the connections that have not sent a byte. A listener that is full
//! asks it to let the oldest one go ([`SilentLedger::evict_oldest`]), so a client that speaks takes the place of
//! one that does not. A connection that has spoken is never in the ledger, so the clients that are served are never
//! the ones let go; a connection is let go only once it is [`SilentLedger::new`]'s `min_age` old, so a client
//! that is only slow to start is not. The ledger holds one entry a silent connection and nothing else: its size is
//! the listener's own bound.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use tokio_util::sync::{CancellationToken, WaitForCancellationFuture, WaitForCancellationFutureOwned};

/// What [`SilentEntry::evicted_owned`] resolves.
pub type Evicted = WaitForCancellationFutureOwned;

struct Inner {
    next: u64,
    /// Oldest first: the key is the order of arrival.
    entries: BTreeMap<u64, (Instant, CancellationToken)>,
}

/// The silent connections of one listener (cloning shares the list).
#[derive(Clone)]
pub struct SilentLedger {
    inner: Arc<Mutex<Inner>>,
    min_age: Duration,
}

impl std::fmt::Debug for SilentLedger {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SilentLedger").field("silent", &self.len()).field("min_age", &self.min_age).finish()
    }
}

impl SilentLedger {
    /// A ledger that lets a connection go only once it has been silent for `min_age`.
    pub fn new(min_age: Duration) -> Self {
        Self { inner: Arc::new(Mutex::new(Inner { next: 0, entries: BTreeMap::new() })), min_age }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A connection was accepted: it is silent until [`SilentEntry::spoke`] (or its drop).
    pub fn enter(&self) -> SilentEntry {
        let token = CancellationToken::new();
        let mut inner = self.lock();
        inner.next = inner.next.wrapping_add(1);
        let id = inner.next;
        inner.entries.insert(id, (Instant::now(), token.clone()));
        drop(inner);
        SilentEntry { ledger: self.clone(), id, token, silent: true }
    }

    /// Lets the oldest silent connection that is at least `min_age` old go (its [`SilentEntry::evicted`]
    /// fires); false when there is none.
    pub fn evict_oldest(&self) -> bool {
        let mut inner = self.lock();
        let Some((&id, &(since, _))) = inner.entries.iter().next() else { return false };
        if since.elapsed() < self.min_age {
            return false;
        }
        if let Some((_, token)) = inner.entries.remove(&id) {
            drop(inner);
            token.cancel();
            return true;
        }
        false
    }

    /// How many connections are silent now.
    pub fn len(&self) -> usize {
        self.lock().entries.len()
    }

    /// Whether no connection is silent.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// One silent connection's place in a [`SilentLedger`]; gone from it once the connection speaks, is let go or is
/// dropped.
pub struct SilentEntry {
    ledger: SilentLedger,
    id: u64,
    token: CancellationToken,
    silent: bool,
}

impl SilentEntry {
    /// The connection sent its first byte: it is no longer let go for a newcomer.
    pub fn spoke(&mut self) {
        if self.silent {
            self.silent = false;
            self.ledger.lock().entries.remove(&self.id);
        }
    }

    /// Whether it has not spoken yet.
    pub fn is_silent(&self) -> bool {
        self.silent
    }

    /// Resolves when the ledger lets this connection go.
    pub fn evicted(&self) -> WaitForCancellationFuture<'_> {
        self.token.cancelled()
    }

    /// The same future, owning its handle: for a connection that keeps it in a field.
    pub fn evicted_owned(&self) -> Evicted {
        self.token.clone().cancelled_owned()
    }

    /// A handle that is cancelled when the ledger lets this connection go.
    pub fn token(&self) -> CancellationToken {
        self.token.clone()
    }
}

impl Drop for SilentEntry {
    fn drop(&mut self) {
        self.spoke();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_oldest_silent_connection_goes_first_and_only_once_old_enough() {
        let ledger = SilentLedger::new(Duration::from_millis(60));
        let (a, b) = (ledger.enter(), ledger.enter());
        assert_eq!(ledger.len(), 2);
        assert!(!ledger.evict_oldest(), "too young: a client that is only slow to start is kept");
        tokio::time::sleep(Duration::from_millis(80)).await;
        let c = ledger.enter();
        assert!(ledger.evict_oldest());
        assert!(a.token().is_cancelled() && !b.token().is_cancelled(), "the oldest went");
        assert!(ledger.evict_oldest());
        assert!(b.token().is_cancelled());
        assert!(!ledger.evict_oldest(), "the third is too young");
        assert!(!c.token().is_cancelled());
        assert_eq!(ledger.len(), 1);
    }

    #[tokio::test]
    async fn a_connection_that_spoke_is_never_let_go() {
        let ledger = SilentLedger::new(Duration::ZERO);
        let (mut a, b) = (ledger.enter(), ledger.enter());
        a.spoke();
        assert!(!a.is_silent());
        assert_eq!(ledger.len(), 1);
        assert!(ledger.evict_oldest());
        assert!(!a.token().is_cancelled() && b.token().is_cancelled());
        assert!(!ledger.evict_oldest(), "nothing silent is left");
    }

    #[tokio::test]
    async fn a_dropped_entry_leaves_the_ledger_and_the_ledger_is_bounded_by_its_entries() {
        let ledger = SilentLedger::new(Duration::ZERO);
        let entries: Vec<_> = (0..500).map(|_| ledger.enter()).collect();
        assert_eq!(ledger.len(), 500);
        drop(entries);
        assert!(ledger.is_empty());
        let one = ledger.enter();
        drop(one);
        assert!(!ledger.evict_oldest());
    }

    #[tokio::test]
    async fn an_evicted_connection_is_told() {
        let ledger = SilentLedger::new(Duration::ZERO);
        let entry = ledger.enter();
        let told = tokio::time::timeout(Duration::from_secs(1), async {
            tokio::join!(entry.evicted(), async { assert!(ledger.evict_oldest()) });
        });
        told.await.unwrap();
    }
}
