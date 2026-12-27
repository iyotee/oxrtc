//! The connections of one source: how many may be open (per origin, per
//! source, and across every source of the process), and the idle ones kept
//! for the next request.
//!
//! A permit is held from the moment a request starts to connect until its body
//! has been read (or dropped), so a source that never reads what it asked for
//! cannot hold more than its share, and a hostile origin that never answers
//! holds one permit for as long as the request's deadline, not for ever.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::Instant;

use crate::fetch::{Conn, Origin};

/// Connections open to one origin at once.
pub const PER_ORIGIN: usize = 4;
/// Connections open for one source at once.
pub const PER_SOURCE: usize = 8;
/// Connections open across all HLS sources (`sources.hls_max_connections`).
pub const GLOBAL: usize = 256;
/// A connection idle longer than this is closed, not reused: servers close a
/// kept-alive connection after a few seconds to a minute.
pub const IDLE_KEEP: Duration = Duration::from_secs(30);

/// A process-wide budget of connections, shared by every source.
#[derive(Debug, Clone)]
pub struct Budget(Arc<Semaphore>);

impl Budget {
    /// A budget of `connections` at once.
    #[must_use]
    pub fn new(connections: usize) -> Self {
        Self(Arc::new(Semaphore::new(connections.max(1))))
    }

    /// Connections not in use.
    #[must_use]
    pub fn available(&self) -> usize {
        self.0.available_permits()
    }
}

impl Default for Budget {
    fn default() -> Self {
        Self::new(GLOBAL)
    }
}

/// The three permits a request holds.
pub(crate) struct Permits {
    _origin: OwnedSemaphorePermit,
    _source: OwnedSemaphorePermit,
    _global: OwnedSemaphorePermit,
}

struct Idle {
    conn: Conn,
    since: Instant,
}

/// Permits and idle connections of one source.
pub(crate) struct Pool {
    source: Arc<Semaphore>,
    global: Budget,
    origins: Mutex<HashMap<Origin, Arc<Semaphore>>>,
    idle: Mutex<HashMap<Origin, Vec<Idle>>>,
}

impl Pool {
    pub(crate) fn new(global: Budget) -> Self {
        Self {
            source: Arc::new(Semaphore::new(PER_SOURCE)),
            global,
            origins: Mutex::new(HashMap::new()),
            idle: Mutex::new(HashMap::new()),
        }
    }

    /// Waits for the right to hold a connection to `origin`.
    pub(crate) async fn acquire(&self, origin: &Origin) -> Result<Permits, &'static str> {
        let per_origin = {
            let mut map = self.origins.lock().map_err(|_| "pool poisoned")?;
            map.entry(origin.clone()).or_insert_with(|| Arc::new(Semaphore::new(PER_ORIGIN))).clone()
        };
        let closed = "connection budget closed";
        let origin_permit = per_origin.acquire_owned().await.map_err(|_| closed)?;
        let source = self.source.clone().acquire_owned().await.map_err(|_| closed)?;
        let global = self.global.0.clone().acquire_owned().await.map_err(|_| closed)?;
        Ok(Permits { _origin: origin_permit, _source: source, _global: global })
    }

    /// An idle connection to `origin` that is still open, if there is one.
    pub(crate) fn take(&self, origin: &Origin) -> Option<Conn> {
        let mut idle = self.idle.lock().ok()?;
        let list = idle.get_mut(origin)?;
        while let Some(candidate) = list.pop() {
            if candidate.since.elapsed() < IDLE_KEEP && !candidate.conn.sender.is_closed() {
                return Some(candidate.conn);
            }
        }
        None
    }

    /// Keeps `conn` for the next request. At most [`PER_ORIGIN`] are kept.
    pub(crate) fn put(&self, conn: Conn) {
        if conn.sender.is_closed() {
            return;
        }
        if let Ok(mut idle) = self.idle.lock() {
            let list = idle.entry(conn.origin.clone()).or_default();
            list.retain(|i| i.since.elapsed() < IDLE_KEEP && !i.conn.sender.is_closed());
            if list.len() < PER_ORIGIN {
                list.push(Idle { conn, since: Instant::now() });
            }
        }
    }
}
