//! The memory accounts the heap profile reads (F21D2, D152): every bound the
//! server keeps has an owner, and each reports the bytes it holds. Nothing
//! here copies a frame or takes a lock for longer than a read of a counter.
//!
//! | Owner chain | What it is |
//! |---|---|
//! | `stream <name>;gop cache` | the group of pictures the sources of the stream keep for a newcomer (`api.gop_cache_mib`) |
//! | `stream <name>;consumer queues` | the frames waiting for the stream's readers (`queue=`, D16) |
//! | `api.output_memory;held outside queues` | what the budget of the HTTP and WebSocket readers holds beyond their queues: the HLS windows (D45) |
//! | `api.log ring` | the lines `GET /api/log` answers |
//! | `api.stills cache` | the snapshots `frame.jpeg` keeps for `cache=` |
//! | `process;unattributed` | the process's resident memory that no account above claims: the runtime, the stacks, the codecs, a socket's buffers |

use oxrtc_diag::Heap;

use crate::ApiState;

/// The process's resident bytes, from the binary (the library has no
/// operating system call of its own).
pub trait ProcessProbe: Send + Sync + std::fmt::Debug {
    /// Resident memory of the process, when this system tells it.
    fn resident_bytes(&self) -> Option<u64>;
    /// The process's threads by name, with how many carry each, when this
    /// system tells it.
    fn threads(&self) -> Option<Vec<(String, u64)>>;
    /// The process's threads one by one, with their CPU time where this
    /// system says it (`GET /api/stack`, F21D4).
    fn thread_table(&self) -> Option<Vec<ThreadRow>> {
        None
    }
}

/// One thread of the process.
#[derive(Debug, Clone, PartialEq)]
pub struct ThreadRow {
    /// The system's id of the thread.
    pub id: u64,
    /// Its name.
    pub name: String,
    /// The CPU time it has used (user and system), in seconds, when known.
    pub cpu_seconds: Option<f64>,
}

/// The accounts now. `resident` is the process's resident memory: what the
/// accounts do not claim of it is shown as one more account, so that the
/// total is the number `top` shows.
pub(crate) fn collect(state: &ApiState, resident: Option<u64>) -> Heap {
    let mut heap = Heap::default();
    for held in state.hub.memory() {
        let owner = format!("stream {}", printable(&held.name));
        heap.add(&[owner.as_str(), "gop cache"], held.gop.bytes, held.gop.items);
        heap.add(&[owner.as_str(), "consumer queues"], held.queues.bytes, held.queues.items);
    }
    if let Some(budget) = state.hub.output_memory() {
        let snapshot = budget.snapshot();
        // The queues are the streams' above: the budget counts them in `held`
        // too, and what is left is held outside any queue.
        let outside = snapshot.held.saturating_sub(budget.queued_bytes());
        heap.add(&["api.output_memory", "held outside queues"], outside, 0);
    }
    if let Some(ring) = &state.logs {
        heap.add(&["api.log ring"], u64::try_from(ring.len()).unwrap_or(u64::MAX), 0);
    }
    let (still_bytes, stills) = state.stills.held();
    heap.add(
        &["api.stills cache"],
        u64::try_from(still_bytes).unwrap_or(u64::MAX),
        u64::try_from(stills).unwrap_or(u64::MAX),
    );
    if let Some(resident) = resident {
        heap.add(&["process", "unattributed"], resident.saturating_sub(heap.total_bytes()), 0);
    }
    heap
}

/// A name for a profile: no control character.
fn printable(name: &str) -> String {
    name.chars().filter(|c| !c.is_control()).take(64).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_in_a_profile_has_no_control_character_and_is_bounded() {
        assert_eq!(printable("cam\n1\u{7}"), "cam1");
        assert_eq!(printable(&"x".repeat(200)).len(), 64);
    }
}
