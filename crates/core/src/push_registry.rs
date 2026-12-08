//! The hub's pushes: added, listed and removed ([`crate::push`]).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio_util::sync::CancellationToken;

use crate::hub::{Hub, validate_name};
use crate::push::{PushDriver, PushOrigin, PushRefusal, PushSnapshot, PushState, PushStatus};
use crate::spec::SourceSpec;

/// One push of the hub.
pub(crate) struct PushEntry {
    pub(crate) id: u64,
    pub(crate) stream: String,
    pub(crate) destination: SourceSpec,
    pub(crate) driver: Arc<dyn PushDriver>,
    pub(crate) protocol: &'static str,
    /// Whether the configuration declares it ([`PushOrigin::Configured`]).
    pub(crate) configured: AtomicBool,
    pub(crate) status: Arc<PushStatus>,
    /// Stops it.
    pub(crate) cancel: CancellationToken,
}

impl PushEntry {
    fn snapshot(&self) -> PushSnapshot {
        let progress = self.status.lock();
        PushSnapshot {
            id: self.id,
            stream: self.stream.clone(),
            url: self.destination.redacted(),
            protocol: self.protocol,
            state: progress.state,
            error: progress.error.clone(),
            remote: progress.remote.clone(),
            bytes: self.status.bytes.load(Ordering::Relaxed),
            uptime: progress.since.map(|since| since.elapsed()),
            restarts: progress.restarts,
            configured: self.configured.load(Ordering::Relaxed),
        }
    }
}

/// The registry. Dropping it (with its hub) stops every push.
#[derive(Default)]
pub(crate) struct Pushers {
    entries: Mutex<Vec<Arc<PushEntry>>>,
    ids: AtomicU64,
}

impl Pushers {
    fn lock(&self) -> MutexGuard<'_, Vec<Arc<PushEntry>>> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes the entry out and stops it. Whether it was there.
    pub(crate) fn remove(&self, id: u64) -> bool {
        let mut entries = self.lock();
        let Some(at) = entries.iter().position(|entry| entry.id == id) else { return false };
        entries.remove(at).cancel.cancel();
        true
    }

    /// Stops every push.
    pub(crate) fn clear(&self) {
        for entry in std::mem::take(&mut *self.lock()) {
            entry.cancel.cancel();
        }
    }
}

impl Drop for Pushers {
    fn drop(&mut self) {
        self.clear();
    }
}

impl Hub {
    /// Adds a push of `stream` to `destination` and starts it. The same
    /// destination for the same stream again is the same push (its id), made
    /// configured if it is now declared so. Must be called on a Tokio runtime.
    pub fn add_push(&self, stream: &str, destination: &str, origin: PushOrigin) -> Result<u64, PushRefusal> {
        let destination = SourceSpec::parse(destination)?;
        let driver = self
            .drivers()
            .push_driver(destination.scheme())
            .ok_or_else(|| PushRefusal::NoDriver(destination.scheme().to_owned()))?;
        driver.check(&destination)?;
        validate_name(stream).map_err(|_| PushRefusal::BadName)?;
        if origin == PushOrigin::Api && self.get(stream).is_none() {
            return Err(PushRefusal::NoStream);
        }
        let limits = self.limits().push;
        let mut entries = self.pushers.lock();
        if let Some(same) = entries.iter().find(|e| e.stream == stream && e.destination == destination) {
            if origin == PushOrigin::Configured {
                same.configured.store(true, Ordering::Relaxed);
            }
            return Ok(same.id);
        }
        if entries.iter().filter(|e| e.stream == stream).count() >= limits.max_per_stream {
            return Err(PushRefusal::TooManyForStream(limits.max_per_stream));
        }
        if entries.len() >= limits.max_total {
            return Err(PushRefusal::TooMany(limits.max_total));
        }
        let id = self.pushers.ids.fetch_add(1, Ordering::Relaxed) + 1;
        let entry = Arc::new(PushEntry {
            id,
            stream: stream.to_owned(),
            protocol: driver.schemes().first().copied().unwrap_or("push"),
            destination,
            driver,
            configured: AtomicBool::new(origin == PushOrigin::Configured),
            status: PushStatus::new(),
            cancel: CancellationToken::new(),
        });
        if self.get(stream).is_none() {
            entry.status.set(PushState::Waiting);
        }
        entries.push(entry.clone());
        drop(entries);
        tracing::info!(stream, push = id, destination = %entry.destination, "push: added");
        tokio::spawn(crate::push_task::supervise(self.me(), self.appeared(), entry));
        Ok(id)
    }

    /// Stops and forgets the push `id`. Whether there was one.
    pub fn remove_push(&self, id: u64) -> bool {
        self.pushers.remove(id)
    }

    /// The pushes of `stream` to `destination`: the one written exactly so,
    /// else every one whose redacted form is that (what a listing shows).
    pub fn find_pushes(&self, stream: &str, destination: &str) -> Vec<u64> {
        let destination = destination.trim();
        let entries = self.pushers.lock();
        let of_stream = || entries.iter().filter(|e| e.stream == stream);
        let exact: Vec<u64> = of_stream().filter(|e| e.destination.expose() == destination).map(|e| e.id).collect();
        if !exact.is_empty() {
            return exact;
        }
        of_stream().filter(|e| e.destination.redacted() == destination).map(|e| e.id).collect()
    }

    /// Every push, in the order they were added.
    pub fn pushes(&self) -> Vec<PushSnapshot> {
        self.pushers.lock().iter().map(|entry| entry.snapshot()).collect()
    }
}
