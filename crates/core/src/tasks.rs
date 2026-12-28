//! The census of long-lived tasks (F21D4): what `GET /api/stack` lists.
//!
//! Go has a goroutine dump; a Tokio task has no name and no owner, so a task
//! that is stuck cannot be told from one that is idle. A task that matters
//! (a listener's accept loop, a source's run, a session) is started through
//! [`spawn_named`] (or wrapped by [`track`] where a `TaskTracker` or a
//! `JoinSet` starts it): a guard registers its kind, a label and the time it
//! started, and removes them when the task ends, finishes, is aborted or
//! panics, since the guard drops with the future.
//!
//! Bounded on purpose: at most [`CENSUS_CAP`] entries are listed. Past that a
//! task still counts (by kind and in the total) and is reported as unlisted,
//! so a flood of sessions cannot grow the registry without bound.
//!
//! A label is a kind plus a stream name plus an index (`source cam1/0`). It
//! never carries input: whatever a caller passes is redacted
//! ([`crate::spec::redact`]), stripped of control characters and cut to
//! [`MAX_LABEL_CHARS`].

use std::collections::BTreeMap;
use std::future::Future;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use tokio::task::JoinHandle;

/// Most tasks the census lists; past it they are counted, not listed.
pub const CENSUS_CAP: usize = 4096;
/// Longest label kept, in characters.
pub const MAX_LABEL_CHARS: usize = 80;

struct Entry {
    kind: &'static str,
    label: String,
    started: Instant,
}

struct Registry {
    next: u64,
    entries: BTreeMap<u64, Entry>,
    by_kind: BTreeMap<&'static str, u64>,
    /// Tasks alive that the cap kept out of `entries`.
    unlisted: u64,
}

static REGISTRY: Mutex<Registry> =
    Mutex::new(Registry { next: 0, entries: BTreeMap::new(), by_kind: BTreeMap::new(), unlisted: 0 });

fn registry() -> MutexGuard<'static, Registry> {
    REGISTRY.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Holds a task in the census; drops with the task.
#[derive(Debug)]
#[must_use = "the task is in the census while the guard lives"]
pub struct TaskGuard {
    kind: &'static str,
    /// `None` for a task the cap kept out of the list.
    id: Option<u64>,
}

impl Drop for TaskGuard {
    fn drop(&mut self) {
        let mut registry = registry();
        match self.id {
            Some(id) => {
                registry.entries.remove(&id);
            }
            None => registry.unlisted = registry.unlisted.saturating_sub(1),
        }
        if let Some(count) = registry.by_kind.get_mut(self.kind) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                registry.by_kind.remove(self.kind);
            }
        }
    }
}

/// A label fit to show: no secret, no control character, bounded.
pub(crate) fn clean_label(label: &str) -> String {
    crate::spec::redact(label).chars().filter(|c| !c.is_control()).take(MAX_LABEL_CHARS).collect()
}

/// Puts a task in the census until the guard drops. `kind` is a short fixed
/// word (`source`, `listener`, `session`); `label` names the instance.
pub fn register(kind: &'static str, label: &str) -> TaskGuard {
    let label = clean_label(label);
    let mut registry = registry();
    *registry.by_kind.entry(kind).or_default() += 1;
    if registry.entries.len() >= CENSUS_CAP {
        registry.unlisted += 1;
        return TaskGuard { kind, id: None };
    }
    let id = registry.next;
    registry.next += 1;
    registry.entries.insert(id, Entry { kind, label, started: Instant::now() });
    TaskGuard { kind, id: Some(id) }
}

/// `tokio::spawn`, with the task in the census while it lives.
pub fn spawn_named<F>(kind: &'static str, label: &str, future: F) -> JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    tokio::spawn(track(kind, label, future))
}

/// The future, in the census from now until it ends or is dropped: for a
/// `TaskTracker`, a `JoinSet` or a runtime handle that starts it.
pub fn track<F: Future>(kind: &'static str, label: &str, future: F) -> impl Future<Output = F::Output> + use<F> {
    let guard = register(kind, label);
    async move {
        let _guard = guard;
        future.await
    }
}

/// One task of the census.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskRow {
    /// Its kind.
    pub kind: &'static str,
    /// Its label.
    pub label: String,
    /// How long it has run.
    pub age: Duration,
}

/// What the census holds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Census {
    /// Every task alive, listed or not.
    pub total: u64,
    /// Tasks alive per kind, by name.
    pub by_kind: Vec<(&'static str, u64)>,
    /// The oldest tasks first, at most the number asked.
    pub oldest: Vec<TaskRow>,
    /// Tasks alive that the cap keeps out of the list.
    pub unlisted: u64,
}

/// The census now, with the `oldest` longest-running tasks.
pub fn census(oldest: usize) -> Census {
    let now = Instant::now();
    let registry = registry();
    let by_kind: Vec<(&'static str, u64)> = registry.by_kind.iter().map(|(kind, n)| (*kind, *n)).collect();
    // Ids grow with time: the first entries are the oldest.
    let oldest = registry
        .entries
        .values()
        .take(oldest)
        .map(|e| TaskRow { kind: e.kind, label: e.label.clone(), age: now.saturating_duration_since(e.started) })
        .collect();
    Census { total: by_kind.iter().map(|(_, n)| n).sum(), by_kind, oldest, unlisted: registry.unlisted }
}

/// The numbers of the runtime the caller runs on, when it runs on one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RuntimeNumbers {
    /// Worker threads.
    pub workers: usize,
    /// Tasks the runtime holds, named or not.
    pub alive_tasks: usize,
    /// Tasks waiting in its global queue.
    pub global_queue: usize,
}

/// The current runtime's numbers; `None` outside a runtime.
pub fn runtime_numbers() -> Option<RuntimeNumbers> {
    let handle = tokio::runtime::Handle::try_current().ok()?;
    let metrics = handle.metrics();
    Some(RuntimeNumbers {
        workers: metrics.num_workers(),
        alive_tasks: metrics.num_alive_tasks(),
        global_queue: metrics.global_queue_depth(),
    })
}

#[cfg(test)]
#[path = "tasks_tests.rs"]
mod tests;
