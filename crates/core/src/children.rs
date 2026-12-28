//! The FFmpeg processes the server started, for `GET /api/stack` (F21D4).
//!
//! The one chokepoint that starts an FFmpeg registers it here with a role
//! (`source`, `stills`, `play`, `probe`...); the guard it holds removes the
//! row when the process is dropped. Bounded: past [`MAX_CHILDREN`] rows a
//! process still counts but is not listed.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// Most processes listed.
pub const MAX_CHILDREN: usize = 1024;

struct Registry {
    next: u64,
    rows: BTreeMap<u64, (u32, &'static str, Instant)>,
    unlisted: u64,
}

static REGISTRY: Mutex<Registry> = Mutex::new(Registry { next: 0, rows: BTreeMap::new(), unlisted: 0 });

fn registry() -> MutexGuard<'static, Registry> {
    REGISTRY.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Holds a process in the list until it drops.
#[derive(Debug)]
#[must_use = "the process is listed while the guard lives"]
pub struct ChildGuard(Option<u64>);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let mut registry = registry();
        match self.0 {
            Some(id) => {
                registry.rows.remove(&id);
            }
            None => registry.unlisted = registry.unlisted.saturating_sub(1),
        }
    }
}

/// Lists the process `pid`, started for `role`, until the guard drops.
pub fn register(pid: u32, role: &'static str) -> ChildGuard {
    let mut registry = registry();
    if registry.rows.len() >= MAX_CHILDREN {
        registry.unlisted += 1;
        return ChildGuard(None);
    }
    let id = registry.next;
    registry.next += 1;
    registry.rows.insert(id, (pid, role, Instant::now()));
    ChildGuard(Some(id))
}

/// One process of the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChildRow {
    /// Its process id.
    pub pid: u32,
    /// What it was started for.
    pub role: &'static str,
    /// How long it has run.
    pub age: Duration,
}

/// The processes now, oldest first, and how many more the cap keeps out.
pub fn list() -> (Vec<ChildRow>, u64) {
    let now = Instant::now();
    let registry = registry();
    let rows = registry
        .rows
        .values()
        .map(|(pid, role, started)| ChildRow { pid: *pid, role, age: now.saturating_duration_since(*started) })
        .collect();
    (rows, registry.unlisted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_process_is_listed_until_its_guard_drops() {
        let guard = register(424_242, "t_child_role");
        let (rows, _) = list();
        assert!(rows.iter().any(|r| r.pid == 424_242 && r.role == "t_child_role"));
        drop(guard);
        let (rows, _) = list();
        assert!(rows.iter().all(|r| r.pid != 424_242));
    }
}
