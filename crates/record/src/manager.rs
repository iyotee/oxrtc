//! The recorders kept matched to the hub's streams.
//!
//! [`Manager::reconcile`] looks at the streams the hub has now and at
//! `record:`: it starts a recorder for each stream selected and without one,
//! stops those of streams removed or no longer selected, and replaces those
//! whose stream was made again, was given other sources or other settings.
//! [`Manager::start`] runs it every second and when [`Manager::wake`] says
//! so, which is how a stream added by the API is recorded.
//!
//! At most `record.max_streams` recorders run; the streams past it are listed
//! as refused. With `*`, a stream whose every source reads this server (a
//! transcode or a filtered view of another stream) is left out: it is
//! recorded when an entry names it.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, SystemTime};

use oxrtc_core::publisher::is_ingest_spec;
use oxrtc_core::{CancellationToken, Hub, SourceSpec, Stream};
use tokio::sync::Notify;
use tokio::task::JoinHandle;

use crate::recorder::{Pauses, Recorder};
use crate::section::{RecordSection, RecordSettings};
use crate::select::By;
use crate::sink::SinkFactory;
use crate::status::{Board, State, Stats, Status, Totals};

/// How often the recorders are matched to the streams.
pub const RECONCILE_EVERY: Duration = Duration::from_secs(1);

/// A recorder that runs.
#[derive(Debug)]
struct Entry {
    handle: JoinHandle<()>,
    cancel: CancellationToken,
    board: Board,
    /// What it records: a stream made again, given other sources or other
    /// settings takes a new recorder.
    stream: Arc<Stream>,
    sources: Vec<SourceSpec>,
    settings: RecordSettings,
}

#[derive(Debug, Default)]
struct Entries {
    running: BTreeMap<String, Entry>,
    /// Selected and past `max_streams`.
    refused: BTreeSet<String>,
    /// Named in `record.streams` and not a stream of the hub.
    missing: BTreeSet<String>,
    /// Recorders told to stop and still closing their segment.
    stopping: BTreeMap<String, JoinHandle<()>>,
}

/// The recorders of one server.
#[derive(Debug)]
pub struct Manager {
    sinks: Arc<dyn SinkFactory>,
    section: Mutex<Arc<RecordSection>>,
    entries: Mutex<Entries>,
    totals: Arc<Totals>,
    wake: Notify,
    cancel: CancellationToken,
    pauses: Pauses,
}

impl Manager {
    /// A manager writing through `sinks`, with `section` of the configuration.
    pub fn new(section: RecordSection, sinks: Arc<dyn SinkFactory>) -> Arc<Self> {
        Self::with_pauses(section, sinks, Pauses::default())
    }

    pub(crate) fn with_pauses(section: RecordSection, sinks: Arc<dyn SinkFactory>, pauses: Pauses) -> Arc<Self> {
        Arc::new(Self {
            sinks,
            section: Mutex::new(Arc::new(section)),
            entries: Mutex::new(Entries::default()),
            totals: Arc::new(Totals::default()),
            wake: Notify::new(),
            cancel: CancellationToken::new(),
            pauses,
        })
    }

    /// Records the streams of `hub` until [`Manager::shutdown`], or until the
    /// hub is gone. Must be called within a tokio runtime.
    pub fn start(self: &Arc<Self>, hub: &Arc<Hub>) {
        let manager = self.clone();
        let hub: Weak<Hub> = Arc::downgrade(hub);
        tokio::spawn(async move {
            let mut every = tokio::time::interval(RECONCILE_EVERY);
            every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    biased;
                    () = manager.cancel.cancelled() => return,
                    _ = every.tick() => {}
                    () = manager.wake.notified() => {}
                }
                let Some(hub) = hub.upgrade() else { return };
                let section = manager.section();
                manager.reconcile(&hub, &section);
            }
        });
    }

    /// The section it records by.
    pub fn section(&self) -> Arc<RecordSection> {
        self.section.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Records by `section` from now on.
    pub fn configure(&self, section: RecordSection) {
        *self.section.lock().unwrap_or_else(PoisonError::into_inner) = Arc::new(section);
        self.wake();
    }

    /// Looks at the streams again now (one was added, changed or removed).
    pub fn wake(&self) {
        self.wake.notify_one();
    }

    /// Matches the recorders to the streams of `hub` and to `section`. Does
    /// nothing after [`Manager::shutdown`]. Must be called within a tokio
    /// runtime.
    pub fn reconcile(&self, hub: &Arc<Hub>, section: &RecordSection) {
        let wanted = wanted(hub, section);
        let mut entries = self.entries();
        if self.cancel.is_cancelled() {
            return;
        }
        let entries = &mut *entries;
        entries.stopping.retain(|_, handle| !handle.is_finished());
        let stale: Vec<String> = entries
            .running
            .iter()
            .filter(|(name, entry)| {
                !wanted.get(name.as_str()).is_some_and(|(stream, settings)| {
                    Arc::ptr_eq(stream, &entry.stream)
                        && *settings == entry.settings
                        && sources(stream) == entry.sources
                        && !entry.handle.is_finished()
                })
            })
            .map(|(name, _)| name.clone())
            .collect();
        for name in stale {
            if let Some(entry) = entries.running.remove(&name) {
                entry.cancel.cancel();
                entries.stopping.insert(name, entry.handle);
            }
        }
        entries.missing = if section.enabled {
            let named = section.streams.named();
            named.into_iter().filter(|name| hub.get(name).is_none()).map(str::to_owned).collect()
        } else {
            BTreeSet::new()
        };
        let mut refused = BTreeSet::new();
        for (name, (stream, settings)) in wanted {
            if entries.running.contains_key(&name) {
                continue;
            }
            if entries.running.len() >= section.max_streams {
                if !entries.refused.contains(&name) {
                    tracing::warn!(
                        stream = %name,
                        max_streams = section.max_streams,
                        "record: not recorded: record.max_streams recorders run already"
                    );
                }
                refused.insert(name);
                continue;
            }
            let previous = entries.stopping.remove(&name);
            entries.running.insert(name, self.begin(hub, stream, settings, previous));
        }
        entries.refused = refused;
    }

    /// Starts the recorder of `stream`, once `previous`, the one it replaces,
    /// has closed its segment: one writer a stream.
    fn begin(
        &self,
        hub: &Arc<Hub>,
        stream: Arc<Stream>,
        settings: RecordSettings,
        previous: Option<JoinHandle<()>>,
    ) -> Entry {
        let board = Board::new(stream.name(), self.totals.clone());
        let cancel = self.cancel.child_token();
        let recorder = Recorder {
            sink: self.sinks.sink(stream.name(), &settings),
            stream: stream.clone(),
            settings: settings.clone(),
            // The wall time of the hub's timeline, as HLS dates its segments.
            epoch_wall: SystemTime::now().checked_sub(hub.epoch().elapsed()).unwrap_or(SystemTime::UNIX_EPOCH),
            board: board.clone(),
            cancel: cancel.clone(),
            pauses: self.pauses,
        };
        tracing::info!(stream = stream.name(), "record: recording");
        let handle = tokio::spawn(async move {
            if let Some(previous) = previous {
                let _ = previous.await;
            }
            recorder.run().await;
        });
        Entry { handle, cancel, board, sources: sources(&stream), stream, settings }
    }

    /// Every stream recorded, refused or named and missing, by name.
    pub fn status(&self) -> Vec<Status> {
        let entries = self.entries();
        let mut all: BTreeMap<&str, Status> = BTreeMap::new();
        for name in &entries.missing {
            let mut status = Status::new(name, State::Waiting);
            status.last_error = Some("no such stream".to_owned());
            all.insert(name, status);
        }
        for name in &entries.refused {
            all.insert(name, Status::new(name, State::Refused));
        }
        for (name, entry) in &entries.running {
            all.insert(name, entry.board.read());
        }
        all.into_values().collect()
    }

    /// The counters of every recorder, past ones included.
    pub fn stats(&self) -> Stats {
        let entries = self.entries();
        let recording = entries.running.values().filter(|e| e.board.read().state == State::Recording).count();
        Stats { recorders: entries.running.len(), recording, refused: entries.refused.len(), ..self.totals.stats() }
    }

    /// Stops every recorder and waits for each to close its segment. No
    /// recorder starts afterwards.
    pub async fn shutdown(&self) {
        let handles: Vec<JoinHandle<()>> = {
            let mut entries = self.entries();
            self.cancel.cancel();
            let entries = std::mem::take(&mut *entries);
            entries.running.into_values().map(|e| e.handle).chain(entries.stopping.into_values()).collect()
        };
        for handle in handles {
            let _ = handle.await;
        }
    }

    fn entries(&self) -> MutexGuard<'_, Entries> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The streams to record now, each with its settings.
fn wanted(hub: &Hub, section: &RecordSection) -> BTreeMap<String, (Arc<Stream>, RecordSettings)> {
    if !section.enabled {
        return BTreeMap::new();
    }
    hub.streams()
        .into_iter()
        .filter_map(|stream| {
            let (by, entry) = section.streams.pick(stream.name())?;
            if by == By::Any && stream.reads_only_this_server() {
                return None;
            }
            let settings = entry.over(&section.settings);
            Some((stream.name().to_owned(), (stream, settings)))
        })
        .collect()
}

/// The sources of the stream's own entry: a client that publishes into it
/// adds one of its own, which is no change of the stream.
fn sources(stream: &Stream) -> Vec<SourceSpec> {
    stream.specs().filter(|spec| !is_ingest_spec(spec)).collect()
}

#[cfg(test)]
#[path = "manager_tests.rs"]
mod tests;
