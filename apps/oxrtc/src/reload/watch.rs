//! The file watcher (PLAN-F22-CONFIG.md, `F22RL2`). It polls: no dependency,
//! and polling is what keeps working on a Docker bind mount, a network file
//! system and a Windows share mode where an event API loses events.
//!
//! Every `app.watch_poll_ms` it takes the stamp of each file source (and of
//! the files in `$CREDENTIALS_DIRECTORY`, which a `${}` may read): the
//! length, the modification time, which file it is and where its path leads.
//! [`super::track::Tracker`] decides from the stamps when a reload is due;
//! only then is a file read, and only to hash it: a `touch` is no reload.
//! The reload itself is the engine's, as `POST /api/reload` asks it.
//!
//! The watcher never writes, and the paths are the operator's (`-c`,
//! `OXRTC_CONFIG`), never read from a file's content.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use oxrtc_api::config::{AppSection, Layer};
use tokio::sync::watch::Sender;

use super::track::{Entry, Seen, Stamp, Tracker, Verdict};
use super::{Applied, Change, Component, Prepared};

/// The most a file contributes to the hash: a configuration is never larger
/// than this, and a file that is is read as far as this and no further.
const MAX_HASHED: u64 = 1 << 20;

/// The most files read from `$CREDENTIALS_DIRECTORY`.
const MAX_CREDENTIALS: usize = 64;

/// What the watcher runs on: `app.watch`, `app.watch_poll_ms`,
/// `app.watch_settle_ms` (live) and `app.reload_min_interval_ms` (as it was
/// at start, like the route that shares it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WatchSettings {
    /// Whether the files are watched.
    pub watch: bool,
    /// How often they are looked at.
    pub poll: Duration,
    /// How long a changed file must stay as it is.
    pub settle: Duration,
    /// The least time between two reloads.
    pub interval: Duration,
}

impl WatchSettings {
    /// What `app` asks for.
    pub fn of(app: &AppSection) -> Self {
        Self {
            watch: app.watching(),
            poll: app.watch_poll(),
            settle: app.watch_settle(),
            interval: app.reload_min_interval(),
        }
    }
}

/// What was seen of the files before a reload read them.
#[derive(Debug, Clone)]
pub struct Snapshot {
    stamps: Vec<Entry>,
    hash: u64,
}

/// The answer of one look.
#[derive(Debug)]
pub enum Poll {
    /// Nothing to do.
    Nothing,
    /// The files changed and stayed changed: reload from this snapshot.
    Reload(Snapshot),
}

/// The metadata of `path`, and of where it leads.
fn stamp(path: &Path) -> Stamp {
    let meta = std::fs::metadata(path).ok()?;
    Some(Seen {
        len: meta.len(),
        modified: meta.modified().ok(),
        identity: identity(&meta),
        real: std::fs::canonicalize(path).ok(),
    })
}

#[cfg(unix)]
fn identity(meta: &std::fs::Metadata) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    Some((meta.dev(), meta.ino()))
}

/// Windows: the creation time (std has no volume serial number on stable).
/// A file written anew and renamed over the old one is created again.
#[cfg(windows)]
fn identity(meta: &std::fs::Metadata) -> Option<(u64, u64)> {
    use std::os::windows::fs::MetadataExt;
    Some((0, meta.creation_time()))
}

#[cfg(not(any(unix, windows)))]
fn identity(_: &std::fs::Metadata) -> Option<(u64, u64)> {
    None
}

/// The files of `$CREDENTIALS_DIRECTORY`, by name.
fn credentials() -> Vec<PathBuf> {
    let Some(dir) = std::env::var_os("CREDENTIALS_DIRECTORY").filter(|v| !v.is_empty()) else {
        return Vec::new();
    };
    let Ok(read) = std::fs::read_dir(PathBuf::from(dir)) else { return Vec::new() };
    let mut files: Vec<PathBuf> = read.filter_map(Result::ok).map(|entry| entry.path()).collect();
    files.sort();
    files.truncate(MAX_CREDENTIALS);
    files
}

/// What watches the files of one running server.
pub struct Watcher {
    files: Vec<PathBuf>,
    tracker: Tracker,
    /// The hash of the files as the running configuration read them.
    hash: u64,
    /// Files already said to be gone: said once, until they are back.
    said_gone: Vec<PathBuf>,
    began: Instant,
}

impl Watcher {
    /// A watcher of the file layers of a server that has just loaded them.
    pub fn new(layers: &[Layer]) -> Self {
        let files = layers
            .iter()
            .filter_map(|layer| match layer {
                Layer::File(path) => Some(path.clone()),
                _ => None,
            })
            .collect();
        let mut watcher =
            Self { files, tracker: Tracker::default(), hash: 0, said_gone: Vec::new(), began: Instant::now() };
        let snapshot = watcher.snapshot();
        watcher.hash = snapshot.hash;
        watcher.tracker = Tracker::new(snapshot.stamps);
        watcher
    }

    fn paths(&self) -> Vec<PathBuf> {
        let mut paths = self.files.clone();
        paths.extend(credentials());
        paths
    }

    /// The stamps and the hash of the files now. Take it BEFORE a reload
    /// reads them: a write that lands in between is then seen as a change
    /// at the next look, where taking it after would lose it.
    pub fn snapshot(&self) -> Snapshot {
        let paths = self.paths();
        let stamps = paths.iter().map(|path| (path.clone(), stamp(path))).collect();
        Snapshot { stamps, hash: hash(&paths) }
    }

    /// One look at the files.
    pub fn poll(&mut self, settings: &WatchSettings) -> Poll {
        let now = self.began.elapsed();
        let paths = self.paths();
        let stamps: Vec<Entry> = paths.iter().map(|path| (path.clone(), stamp(path))).collect();
        for path in self.tracker.gone(&stamps) {
            if !self.said_gone.contains(&path) {
                tracing::warn!("configuration file {} is gone: keeping the running configuration", path.display());
                self.said_gone.push(path);
            }
        }
        self.said_gone.retain(|path| stamps.iter().any(|(p, s)| p == path && s.is_none()));
        match self.tracker.observe(now, &stamps, settings.settle, settings.interval) {
            Verdict::Idle | Verdict::Waiting => Poll::Nothing,
            Verdict::Reload => {
                let snapshot = Snapshot { hash: hash(&paths), stamps };
                if snapshot.hash == self.hash {
                    // A `touch`, a save of the same bytes: nothing to load.
                    self.tracker.loaded(now, snapshot.stamps, false);
                    Poll::Nothing
                } else {
                    Poll::Reload(snapshot)
                }
            }
        }
    }

    /// The files were loaded from `snapshot` (by this watcher's reload or by
    /// an other trigger's): what the next look is compared with.
    pub fn adopt(&mut self, snapshot: Snapshot) {
        self.hash = snapshot.hash;
        self.tracker.loaded(self.began.elapsed(), snapshot.stamps, true);
    }
}

/// A hash of the files' content, the paths in order; an absent file counts
/// for what it is. Not a defence against anything: a stamp moved, and this
/// says whether the bytes did.
fn hash(paths: &[PathBuf]) -> u64 {
    let mut hasher = DefaultHasher::new();
    for path in paths {
        path.hash(&mut hasher);
        // Only a regular file is opened: opening a FIFO with no writer never
        // returns, and this runs with the watcher's lock held, so a file
        // replaced by one would stop every reload.
        if std::fs::metadata(path).is_ok_and(|meta| !meta.is_file()) {
            1u8.hash(&mut hasher);
            continue;
        }
        match std::fs::File::open(path) {
            Ok(file) => {
                let mut bytes = Vec::new();
                let read = file.take(MAX_HASHED).read_to_end(&mut bytes);
                (read.is_ok(), bytes).hash(&mut hasher);
            }
            Err(_) => 0u8.hash(&mut hasher),
        }
    }
    hasher.finish()
}

/// Claims `app.watch`, `app.watch_poll_ms` and `app.watch_settle_ms`, so that
/// a reload applies them: the watcher reads the new values at its next look.
pub struct WatchComponent {
    settings: Sender<WatchSettings>,
}

impl WatchComponent {
    /// A component that moves `settings`.
    pub fn new(settings: Sender<WatchSettings>) -> Self {
        Self { settings }
    }
}

struct PreparedWatch {
    settings: Sender<WatchSettings>,
    watch: bool,
    poll: Duration,
    settle: Duration,
}

impl Prepared for PreparedWatch {
    fn commit(self: Box<Self>) -> Applied {
        let Self { settings, watch, poll, settle } = *self;
        settings.send_modify(|current| {
            if current.watch != watch {
                tracing::info!("configuration watcher {}", if watch { "on" } else { "off" });
            }
            current.watch = watch;
            current.poll = poll;
            current.settle = settle;
        });
        Applied::default()
    }
}

impl Component for WatchComponent {
    fn name(&self) -> &'static str {
        "watch"
    }

    fn prefixes(&self) -> &'static [&'static str] {
        &["app.watch", "app.watch_poll_ms", "app.watch_settle_ms"]
    }

    /// Never refuses: the parser bounded every value.
    fn prepare(&self, change: &Change) -> Result<Box<dyn Prepared>, String> {
        let app = &change.new.app;
        Ok(Box::new(PreparedWatch {
            settings: self.settings.clone(),
            watch: app.watching(),
            poll: app.watch_poll(),
            settle: app.watch_settle(),
        }))
    }
}
