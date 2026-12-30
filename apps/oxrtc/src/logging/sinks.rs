//! Where the log goes, applied live (F22LG3): `log.output` (go2rtc's) and
//! `log.destinations` (MediaMTX's) with `log.file`, `log.file_max_mib` and
//! `log.file_keep`.
//!
//! Every destination is a sink with a queue and a writer thread of its own
//! (`writer.rs`), so a file that blocks never starves standard output, and
//! neither ever blocks a request. A reload keeps the sink of a destination
//! that did not change (a standard output whose reader is slow keeps its
//! queue), opens the ones that are new before anything changes (a file that
//! cannot be opened is a failed prepare that keeps the old sinks), and lets
//! the ones that went away write out what they hold on a thread of their own.

use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use oxrtc_api::config::LogSection;
use oxrtc_logsink::file::FileSink;
use oxrtc_logsink::sink::{Plain, Sink};
use tracing_subscriber::fmt::MakeWriter;

use super::style::{Style, Terminal};
use super::writer::{self, LogFlush, LogWriter};

/// The file of the `file` destination when `log.file` is absent: the working
/// directory's, as go2rtc's `go2rtc.log` and MediaMTX's `mediamtx.log`.
pub const DEFAULT_FILE: &str = "oxrtc.log";

/// The names `log.destinations` and `log.output` take.
pub const NAMES: &str = "stdout, stderr, file";

/// One place the log is written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Destination {
    /// The process's standard output.
    Stdout,
    /// The process's standard error.
    Stderr,
    /// A file, rotated at `max_bytes` (0: never) keeping `keep` old ones.
    File {
        /// Where.
        path: PathBuf,
        /// Rotation size in bytes; 0 never.
        max_bytes: u64,
        /// Rotated files kept.
        keep: u32,
    },
}

impl Destination {
    /// What tells two destinations apart across a reload: the same key keeps
    /// the same sink.
    fn key(&self) -> String {
        match self {
            Self::Stdout => "stdout".to_owned(),
            Self::Stderr => "stderr".to_owned(),
            Self::File { path, max_bytes, keep } => format!("file:{}|{max_bytes}|{keep}", path.display()),
        }
    }
}

/// The destinations `section` asks for, and what it says that is not one.
///
/// Absent `output` and `destinations`: standard output. `destinations` is
/// MediaMTX's list; `output` is go2rtc's single value (`file:<path>` names
/// the file in place); both given, the log goes to both. An empty `output` or
/// an empty list is no sink at all (the ring `GET /api/log` answers is always
/// kept). A name that is not a destination is said; if none is left the log
/// goes to standard output rather than nowhere.
pub fn destinations(section: &LogSection) -> (Vec<Destination>, Vec<String>) {
    let mut said = Vec::new();
    let mut wanted: Vec<(&str, &str)> = Vec::new();
    if let Some(output) = section.output.as_ref().filter(|o| !o.is_empty()) {
        wanted.push(("log.output", output));
    }
    if let Some(list) = &section.destinations {
        wanted.extend(list.iter().map(|name| ("log.destinations", name.as_str())));
    }
    if section.output.is_none() && section.destinations.is_none() {
        wanted.push(("log.output", "stdout"));
    }
    let mut found: Vec<Destination> = Vec::new();
    let mut refused = false;
    for (key, text) in wanted {
        let (name, path) = text.split_once(':').map_or((text, ""), |(n, p)| (n, p.trim()));
        let destination = match name.trim().to_ascii_lowercase().as_str() {
            "stdout" if path.is_empty() => Destination::Stdout,
            "stderr" if path.is_empty() => Destination::Stderr,
            "file" => {
                let path = if path.is_empty() { section.file.as_deref().unwrap_or(DEFAULT_FILE) } else { path };
                Destination::File {
                    path: PathBuf::from(path),
                    max_bytes: section.file_max_mib.saturating_mul(1024 * 1024),
                    keep: section.file_keep,
                }
            }
            _ => {
                said.push(format!("{key} {text:?} is not a destination: {NAMES}"));
                refused = true;
                continue;
            }
        };
        if !found.contains(&destination) {
            found.push(destination);
        }
    }
    if found.is_empty() && refused {
        found.push(Destination::Stdout);
    }
    (found, said)
}

/// A running sink.
struct Active {
    key: String,
    writer: LogWriter,
    _flush: LogFlush,
}

/// Opens what the `stdout` destination writes to: the process's standard
/// output, or the file of a Windows service, which has no console.
pub type Standard = dyn Fn() -> std::io::Result<Box<dyn Sink>> + Send + Sync;

/// The sinks in force: read by every event, changed by a reload.
pub struct SinkSet {
    /// What an event writes to; replaced whole.
    fast: RwLock<Arc<Vec<LogWriter>>>,
    /// The sinks and their threads.
    control: Mutex<Vec<Active>>,
    /// The `stdout` destination, opened again when a reload brings it back.
    standard: Box<Standard>,
    /// Which streams take the colour of the empty `log.format`.
    terminal: Terminal,
}

/// What a reload will do with each sink, decided before anything changes.
pub struct Planned {
    entries: Vec<Entry>,
}

enum Entry {
    Keep(String),
    New(Active),
}

impl SinkSet {
    /// A set with one sink, what `standard` opens: standard output or the
    /// service's file.
    pub fn new(standard: Box<Standard>, terminal: Terminal, style: &Arc<Style>) -> std::io::Result<Arc<Self>> {
        let paints = terminal.paints(terminal.is_terminal);
        let active = start("stdout".to_owned(), standard()?, style, paints)?;
        let set = Self { fast: RwLock::default(), control: Mutex::new(Vec::new()), standard, terminal };
        set.install(vec![active], Vec::new());
        Ok(Arc::new(set))
    }

    /// Opens what `wanted` needs that is not already running. Fails, naming
    /// the file, before anything is changed.
    pub fn plan(&self, wanted: &[Destination], style: &Arc<Style>) -> Result<Planned, String> {
        let running: Vec<String> =
            self.control.lock().unwrap_or_else(PoisonError::into_inner).iter().map(|a| a.key.clone()).collect();
        let mut entries = Vec::new();
        for destination in wanted {
            let key = destination.key();
            if running.contains(&key) {
                entries.push(Entry::Keep(key));
                continue;
            }
            let sink: Box<dyn Sink> = match destination {
                Destination::Stdout => {
                    (self.standard)().map_err(|e| format!("cannot open the log's standard output: {e}"))?
                }
                Destination::Stderr => Box::new(Plain(std::io::stderr())),
                Destination::File { path, max_bytes, keep } => {
                    Box::new(FileSink::open(path, *max_bytes, *keep).map_err(|e| e.to_string())?)
                }
            };
            let paints = match destination {
                Destination::Stdout => self.terminal.paints(self.terminal.is_terminal),
                Destination::Stderr => self.terminal.paints(self.terminal.stderr_terminal),
                Destination::File { .. } => false,
            };
            let active = start(key, sink, style, paints).map_err(|e| format!("cannot start the log writer: {e}"))?;
            entries.push(Entry::New(active));
        }
        Ok(Planned { entries })
    }

    /// Puts a plan in force. The sinks it drops write out what they hold on
    /// threads of their own: one whose reader is stuck must not hold a reload.
    pub fn commit(&self, planned: Planned) {
        let mut current = std::mem::take(&mut *self.control.lock().unwrap_or_else(PoisonError::into_inner));
        let mut next = Vec::new();
        for entry in planned.entries {
            match entry {
                Entry::New(active) => next.push(active),
                Entry::Keep(key) => {
                    if let Some(at) = current.iter().position(|a| a.key == key) {
                        next.push(current.swap_remove(at));
                    }
                }
            }
        }
        self.install(next, current);
    }

    fn install(&self, next: Vec<Active>, retired: Vec<Active>) {
        *self.fast.write().unwrap_or_else(PoisonError::into_inner) =
            Arc::new(next.iter().map(|a| a.writer.clone()).collect());
        *self.control.lock().unwrap_or_else(PoisonError::into_inner) = next;
        if !retired.is_empty() {
            std::thread::spawn(move || drop(retired));
        }
    }

    /// Asks every sink to open its file again (a rename by an external
    /// rotation): `SIGUSR1`. The number of sinks asked.
    pub fn reopen(&self) -> usize {
        let control = self.control.lock().unwrap_or_else(PoisonError::into_inner);
        control.iter().for_each(|a| a.writer.reopen());
        control.len()
    }

    /// Writes out what is queued and stops every thread (at exit).
    pub fn shutdown(&self) {
        *self.fast.write().unwrap_or_else(PoisonError::into_inner) = Arc::default();
        let all = std::mem::take(&mut *self.control.lock().unwrap_or_else(PoisonError::into_inner));
        drop(all);
    }

    /// The keys of the sinks running, in order (for tests and diagnostics).
    pub fn keys(&self) -> Vec<String> {
        self.control.lock().unwrap_or_else(PoisonError::into_inner).iter().map(|a| a.key.clone()).collect()
    }
}

fn start(key: String, sink: Box<dyn Sink>, style: &Arc<Style>, paints: bool) -> std::io::Result<Active> {
    let (writer, flush) = writer::spawn(sink, writer::QUEUE_LINES, style.clone(), paints)?;
    Ok(Active { key, writer, _flush: flush })
}

/// What the formatter writes into: every sink in force, never blocking.
#[derive(Clone)]
pub struct Fanout(pub Arc<SinkSet>);

/// One event's line to every sink.
pub struct Fan(Arc<Vec<LogWriter>>);

impl Write for Fan {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.iter().for_each(|writer| writer.send(buf));
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for Fanout {
    type Writer = Fan;

    fn make_writer(&'a self) -> Fan {
        Fan(self.0.fast.read().unwrap_or_else(PoisonError::into_inner).clone())
    }
}

#[cfg(test)]
#[path = "sinks_tests.rs"]
mod tests;
