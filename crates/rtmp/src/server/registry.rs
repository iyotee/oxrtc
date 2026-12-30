//! The connections held now: what each is doing, how much it has moved, and a
//! way to end one. Bounded by the connection cap: an entry lives as long as
//! the place its connection holds.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

use oxrtc_core::CancellationToken;

/// What a connection is doing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ConnState {
    /// Neither publishing nor playing.
    #[default]
    Idle,
    /// Playing a stream.
    Read,
    /// Publishing one.
    Publish,
}

/// What the commands of a connection said about it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Described {
    pub(super) state: ConnState,
    pub(super) stream: Option<String>,
    pub(super) query: String,
    pub(super) user: Option<String>,
    pub(super) user_agent: String,
}

/// One connection, as it is now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnInfo {
    /// A random UUID.
    pub id: String,
    /// When it was accepted.
    pub created: SystemTime,
    /// The peer.
    pub remote: SocketAddr,
    /// What it is doing.
    pub state: ConnState,
    /// The stream it publishes or plays.
    pub stream: Option<String>,
    /// The query of its address, credentials blanked.
    pub query: String,
    /// The user it authenticated as.
    pub user: Option<String>,
    /// Its `flashVer`, cut short.
    pub user_agent: String,
    /// Bytes read from it.
    pub inbound_bytes: u64,
    /// Bytes written to it.
    pub outbound_bytes: u64,
}

#[derive(Debug)]
struct Entry {
    created: SystemTime,
    remote: SocketAddr,
    described: Mutex<Described>,
    inbound: AtomicU64,
    outbound: AtomicU64,
    cancel: CancellationToken,
    kicked: AtomicBool,
}

type Entries = BTreeMap<String, Arc<Entry>>;

/// The connections of a listener; a clone sees the same ones.
#[derive(Clone, Debug, Default)]
pub struct ConnRegistry {
    entries: Arc<Mutex<Entries>>,
}

impl ConnRegistry {
    fn entries(&self) -> MutexGuard<'_, Entries> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Enters a connection; `None` when no id can be drawn.
    pub(super) fn register(&self, remote: SocketAddr, cancel: CancellationToken) -> Option<Registration> {
        let mut bytes = [0u8; 16];
        aws_lc_rs::rand::fill(&mut bytes).ok()?;
        let id = uuid_text(bytes);
        let entry = Arc::new(Entry {
            created: SystemTime::now(),
            remote,
            described: Mutex::default(),
            inbound: AtomicU64::new(0),
            outbound: AtomicU64::new(0),
            cancel,
            kicked: AtomicBool::new(false),
        });
        self.entries().insert(id.clone(), entry.clone());
        Some(Registration { registry: self.clone(), id, entry })
    }

    /// How many connections are held.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries().len()
    }

    /// Whether none is.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries().is_empty()
    }

    /// Every connection, by id.
    #[must_use]
    pub fn list(&self) -> Vec<ConnInfo> {
        self.entries().iter().map(|(id, entry)| info(id, entry)).collect()
    }

    /// One connection.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<ConnInfo> {
        self.entries().get(id).map(|entry| info(id, entry))
    }

    /// Ends a connection; `false` when there is none of that id.
    pub fn kick(&self, id: &str) -> bool {
        let Some(entry) = self.entries().get(id).cloned() else {
            return false;
        };
        entry.kicked.store(true, Ordering::Release);
        entry.cancel.cancel();
        true
    }
}

fn info(id: &str, entry: &Entry) -> ConnInfo {
    let described = entry.described.lock().unwrap_or_else(PoisonError::into_inner).clone();
    ConnInfo {
        id: id.to_owned(),
        created: entry.created,
        remote: entry.remote,
        state: described.state,
        stream: described.stream,
        query: described.query,
        user: described.user,
        user_agent: described.user_agent,
        inbound_bytes: entry.inbound.load(Ordering::Relaxed),
        outbound_bytes: entry.outbound.load(Ordering::Relaxed),
    }
}

/// 16 random bytes in the shape of a version 4 UUID.
fn uuid_text(mut bytes: [u8; 16]) -> String {
    bytes[6] = bytes[6] & 0x0f | 0x40;
    bytes[8] = bytes[8] & 0x3f | 0x80;
    let mut text = String::with_capacity(36);
    for (i, byte) in bytes.iter().enumerate() {
        if matches!(i, 4 | 6 | 8 | 10) {
            text.push('-');
        }
        for nibble in [byte >> 4, byte & 0x0f] {
            text.push(char::from_digit(u32::from(nibble), 16).unwrap_or('0'));
        }
    }
    text
}

/// A connection's own entry: it leaves the registry when this is dropped.
#[derive(Debug)]
pub(super) struct Registration {
    registry: ConnRegistry,
    id: String,
    entry: Arc<Entry>,
}

impl Registration {
    pub(super) fn id(&self) -> &str {
        &self.id
    }

    pub(super) fn read(&self, bytes: usize) {
        self.entry.inbound.fetch_add(bytes as u64, Ordering::Relaxed);
    }

    pub(super) fn wrote(&self, bytes: usize) {
        self.entry.outbound.fetch_add(bytes as u64, Ordering::Relaxed);
    }

    pub(super) fn describe(&self, change: impl FnOnce(&mut Described)) {
        change(&mut self.entry.described.lock().unwrap_or_else(PoisonError::into_inner));
    }

    pub(super) fn kicked(&self) -> bool {
        self.entry.kicked.load(Ordering::Acquire)
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        self.registry.entries().remove(&self.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peer() -> SocketAddr {
        SocketAddr::from(([127, 0, 0, 1], 5000))
    }

    #[test]
    fn a_connection_is_listed_while_it_is_held_and_no_longer() {
        let registry = ConnRegistry::default();
        let first = registry.register(peer(), CancellationToken::new()).unwrap();
        let second = registry.register(peer(), CancellationToken::new()).unwrap();
        assert_ne!(first.id(), second.id());
        assert_eq!(registry.len(), 2);
        first.read(10);
        first.wrote(3);
        first.describe(|d| d.user_agent = "FMLE/3.0".to_owned());
        let seen = registry.get(first.id()).unwrap();
        assert_eq!((seen.inbound_bytes, seen.outbound_bytes, seen.state), (10, 3, ConnState::Idle));
        assert_eq!(seen.user_agent, "FMLE/3.0");
        drop(first);
        drop(second);
        assert!(registry.is_empty() && registry.list().is_empty());
    }

    #[test]
    fn kick_cancels_that_connection_alone() {
        let registry = ConnRegistry::default();
        let (a, b) = (CancellationToken::new(), CancellationToken::new());
        let first = registry.register(peer(), a.clone()).unwrap();
        let second = registry.register(peer(), b.clone()).unwrap();
        assert!(registry.kick(first.id()));
        assert!(a.is_cancelled() && !b.is_cancelled());
        assert!(first.kicked() && !second.kicked());
        assert!(!registry.kick("00000000-0000-4000-8000-000000000000"));
        assert!(!registry.kick("nonsense"));
    }

    #[test]
    fn an_id_is_a_version_4_uuid() {
        assert_eq!(uuid_text([0xff; 16]), "ffffffff-ffff-4fff-bfff-ffffffffffff");
        assert_eq!(uuid_text([0; 16]), "00000000-0000-4000-8000-000000000000");
    }
}
