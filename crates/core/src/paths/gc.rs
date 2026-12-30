//! The sweeper of dynamic streams (N-PATHS-REGEX PC3): one task per hub,
//! once a second, removes a stream made from the path table that nothing has
//! used for `sourceOnDemandCloseAfter` (at least 5 s). Nothing uses it when it
//! has no consumer (viewer, reader, preload, talk line), no source read
//! through an alias, and no publisher. A stream under the operator's maintenance
//! slate (`Hub::force_gap`) stays until the slate is lifted or ends: removed, it
//! would come back showing the camera to the next reader.
//!
//! MediaMTX 1.21.3 keeps a path made from a pattern with an on-demand source
//! for the close delay of its source, then removes it (measured, plan M6);
//! here the removal is the same, and the count of such paths is bounded.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use tokio::runtime::Handle;
use tokio::time::{Instant, MissedTickBehavior};

use crate::hub::Hub;
use crate::stream::Stream;

/// How often the sweeper looks.
const EVERY: Duration = Duration::from_secs(1);

impl Hub {
    /// Removes the dynamic streams that nothing has used for their grace, and
    /// says how many. The hub runs it every second; a test with a paused
    /// clock may call it.
    pub fn sweep_dynamic(&self) -> usize {
        let mut made = self.paths.made();
        let now = Instant::now();
        let mut gone = Vec::new();
        made.streams.retain(|name, dynamic| {
            let held = dynamic.stream.upgrade();
            let Some(stream) = held.filter(|stream| self.get(name).is_some_and(|at| Arc::ptr_eq(&at, stream))) else {
                return false;
            };
            if stream.in_use() || self.forced_gap(name).is_some() {
                dynamic.idle_since = None;
                return true;
            }
            let since = *dynamic.idle_since.get_or_insert(now);
            if now.saturating_duration_since(since) < dynamic.grace {
                return true;
            }
            gone.push((name.clone(), stream));
            false
        });
        for (name, stream) in &gone {
            tracing::debug!(stream = %name, "unused stream of a path removed");
            self.close_made(name, stream);
        }
        gone.len()
    }

    /// Removes and closes a dynamic stream; the caller holds the lock of the
    /// dynamic streams and has taken its mark out.
    pub(crate) fn close_made(&self, name: &str, stream: &Arc<Stream>) {
        if self.get(name).is_some_and(|at| Arc::ptr_eq(&at, stream)) {
            self.take_out(name);
            stream.close();
            self.forget_beside(name);
        }
    }

    /// Starts the sweeper once, when a runtime is there to run it.
    pub(crate) fn start_path_sweeper(&self) {
        let Ok(handle) = Handle::try_current() else { return };
        if self.paths.sweeping.swap(true, Ordering::AcqRel) {
            return;
        }
        let hub = self.weak();
        handle.spawn(crate::tasks::track("worker", "path sweeper", async move {
            let mut ticks = tokio::time::interval(EVERY);
            ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
            loop {
                ticks.tick().await;
                let Some(hub) = hub.upgrade() else { break };
                hub.sweep_dynamic();
            }
        }));
    }
}
