//! What the recorders announce: a segment that exists on the disk, a segment
//! that is complete. The receivers are the web hooks (F23) and the status;
//! nothing here waits for them.

use std::path::PathBuf;
use std::time::Duration;

use tokio::sync::broadcast;

/// Events kept for a receiver that is slow: the oldest are dropped, and that
/// receiver is told how many.
pub const EVENTS_PENDING: usize = 256;

/// One thing a recorder did.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum RecordEvent {
    /// A segment's file was created, with its first part in it.
    SegmentCreated {
        /// The stream.
        stream: String,
        /// The file, absolute.
        path: PathBuf,
    },
    /// A segment's file is complete: its duration is in its header and no
    /// byte will be added.
    SegmentComplete {
        /// The stream.
        stream: String,
        /// The file, absolute.
        path: PathBuf,
        /// How long it lasts.
        duration: Duration,
        /// Its size on the disk.
        bytes: u64,
    },
}

/// Where the events go: any number of receivers, none of which can slow a
/// recorder.
#[derive(Debug, Clone)]
pub struct Events(broadcast::Sender<RecordEvent>);

impl Default for Events {
    fn default() -> Self {
        Self(broadcast::channel(EVENTS_PENDING).0)
    }
}

impl Events {
    /// A receiver of the events from now on.
    pub fn subscribe(&self) -> broadcast::Receiver<RecordEvent> {
        self.0.subscribe()
    }

    /// Announces `event` to whoever listens; nobody listening is no error.
    pub(crate) fn send(&self, event: RecordEvent) {
        let _ = self.0.send(event);
    }
}
