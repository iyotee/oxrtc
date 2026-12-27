//! The index of Home Assistant's files: the last good reading, behind a cheap
//! swap, followed as the files change.
//!
//! One reading holds the config entries, the entity registry and the device
//! registry ([`crate::files`]) joined into cameras ([`crate::resolve::Table`]).
//! It is read again only when a file's size or modification time moved (a
//! stat of three files, nothing else), by one background task every
//! `hass.refresh_s` and by a source at each dial, so that an address Home
//! Assistant's operator changed is the one the next connection uses, with no
//! restart of either server. A file that is missing, half written or damaged
//! keeps the last good reading and says so once; the first reading that
//! works says so too.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, SystemTime};

use oxrtc_core::SourceSpec;

use crate::files::{
    Candidate, Device, Entity, FileError, Shape, StorageFile, candidates, read_config_entries, read_devices,
    read_entities, read_file,
};
use crate::resolve::{MAX_KEY_CHARS, Table};
use crate::seam::{Found, Resolution, StaticSources};

/// How long a file that failed to parse is left before the one re-read (Home
/// Assistant writes by rename, so this is rarely needed).
const RETRY_AFTER: Duration = Duration::from_millis(100);

/// Size and modification time of the three files.
type Fingerprint = [Option<(u64, Option<SystemTime>)>; 3];

/// What a refresh did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refresh {
    /// No file moved since the last reading (or the last try).
    Unchanged,
    /// A new reading is in place: this many cameras.
    Updated(usize),
    /// The files could not be read: the last good reading stays.
    Kept,
}

struct State {
    /// What the files looked like at the last try, good or not.
    tried: Option<Fingerprint>,
    /// Whether the failure being lived with was already said.
    warned: bool,
}

/// The camera files of one Home Assistant, and the operator's own table.
pub struct HassIndex {
    /// `hass.config`; `None` when only the operator's own table is used.
    dir: Option<PathBuf>,
    manual: Vec<(String, SourceSpec)>,
    table: RwLock<Arc<Table>>,
    state: Mutex<State>,
    loaded: AtomicBool,
    why_not: Mutex<String>,
}

impl std::fmt::Debug for HassIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HassIndex")
            .field("loaded", &self.loaded.load(Ordering::Relaxed))
            .field("manual", &self.manual.len())
            .finish_non_exhaustive()
    }
}

impl HassIndex {
    /// An index of the configuration directory `dir` (none: the table alone) and of `manual`
    /// (`hass.entities`: a name and the source that serves it, searched
    /// first), read once now. A manual entry that is not a source, repeats a
    /// name or is itself a `hass:` source is refused naming its key.
    pub fn open(dir: Option<&Path>, manual: &[(String, String)]) -> Result<Arc<Self>, String> {
        let mut table: Vec<(String, SourceSpec)> = Vec::with_capacity(manual.len());
        for (name, text) in manual {
            let spec = SourceSpec::parse(text).map_err(|e| format!("hass.entities.{name}: {e}"))?;
            if spec.scheme() == "hass" {
                return Err(format!("hass.entities.{name}: a hass: source cannot resolve to another"));
            }
            if table.iter().any(|(seen, _)| seen == name) {
                return Err(format!("hass.entities.{name}: named twice"));
            }
            table.push((name.clone(), spec));
        }
        let index = Arc::new(Self {
            dir: dir.map(Path::to_path_buf),
            manual: table,
            table: RwLock::new(Arc::new(Table::default())),
            state: Mutex::new(State { tried: None, warned: false }),
            loaded: AtomicBool::new(dir.is_none()),
            why_not: Mutex::new("Home Assistant's files have not been read yet".to_owned()),
        });
        index.refresh_files();
        Ok(index)
    }

    /// The cameras of the last good reading.
    pub fn cameras(&self) -> usize {
        self.table().len()
    }

    /// Whether a reading of the files succeeded at least once.
    pub fn loaded(&self) -> bool {
        self.loaded.load(Ordering::Acquire)
    }

    fn table(&self) -> Arc<Table> {
        match self.table.read() {
            Ok(guard) => guard.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }

    /// The files read again when one moved. Blocking.
    pub fn refresh_files(&self) -> Refresh {
        let Some(dir) = &self.dir else { return Refresh::Unchanged };
        let Ok(mut state) = self.state.lock() else { return Refresh::Kept };
        let now = fingerprint(dir);
        if state.tried.as_ref() == Some(&now) {
            return Refresh::Unchanged;
        }
        state.tried = Some(now);
        match read_table(dir) {
            Ok(table) => {
                let cameras = table.len();
                if table.dropped > 0 {
                    tracing::warn!(
                        dropped = table.dropped,
                        "hass: more names than the index holds; some were left out"
                    );
                }
                match self.table.write() {
                    Ok(mut slot) => *slot = Arc::new(table),
                    Err(poisoned) => *poisoned.into_inner() = Arc::new(table),
                }
                if !self.loaded.swap(true, Ordering::AcqRel) || state.warned {
                    tracing::info!(cameras, "hass: Home Assistant's files read");
                }
                state.warned = false;
                Refresh::Updated(cameras)
            }
            Err(why) => {
                if let Ok(mut slot) = self.why_not.lock() {
                    why.clone_into(&mut slot);
                }
                if !state.warned {
                    let kept =
                        if self.loaded() { "the last reading is kept" } else { "no camera is known from the files" };
                    tracing::warn!("hass: Home Assistant's files cannot be read, {kept}: {why}");
                    state.warned = true;
                }
                Refresh::Kept
            }
        }
    }

    /// Reads the files every `every` while the index lives, on a task of its
    /// own (one per index). `None` outside a runtime.
    pub fn follow(self: &Arc<Self>, every: Duration) -> Option<tokio::task::JoinHandle<()>> {
        let handle = tokio::runtime::Handle::try_current().ok()?;
        let weak = Arc::downgrade(self);
        Some(handle.spawn(async move {
            let mut tick = tokio::time::interval(every);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tick.tick().await;
                let Some(index) = weak.upgrade() else { break };
                if tokio::task::spawn_blocking(move || index.refresh_files()).await.is_err() {
                    break;
                }
            }
        }))
    }

    fn manual_lookup(&self, key: &str) -> Option<Resolution> {
        let make = |name: &String, spec: &SourceSpec| {
            Resolution::Found(Found { spec: spec.clone(), shape: Shape::Stream, title: name.clone(), entity_id: None })
        };
        if let Some((name, spec)) = self.manual.iter().find(|(name, _)| name == key) {
            return Some(make(name, spec));
        }
        let folded = key.to_lowercase();
        let mut same = self.manual.iter().filter(|(name, _)| name.to_lowercase() == folded);
        match (same.next(), same.next()) {
            (Some((name, spec)), None) => Some(make(name, spec)),
            (Some((first, _)), Some((second, _))) => Some(Resolution::Ambiguous(format!(
                "ambiguous: hass.entities has {first} and {second}; use the exact name"
            ))),
            _ => None,
        }
    }
}

impl StaticSources for HassIndex {
    fn lookup(&self, key: &str) -> Resolution {
        let key = key.trim();
        if key.chars().count() <= MAX_KEY_CHARS
            && let Some(answer) = self.manual_lookup(key)
        {
            return answer;
        }
        if !self.loaded() {
            let why = self.why_not.lock().map(|w| w.clone()).unwrap_or_default();
            return Resolution::Unavailable(why);
        }
        self.table().lookup(key)
    }

    fn refresh(&self) {
        self.refresh_files();
    }
}

fn fingerprint(dir: &Path) -> Fingerprint {
    let stat =
        |file: StorageFile| std::fs::metadata(file.path(dir)).ok().map(|meta| (meta.len(), meta.modified().ok()));
    [stat(StorageFile::ConfigEntries), stat(StorageFile::EntityRegistry), stat(StorageFile::DeviceRegistry)]
}

/// One whole reading. The device registry only gives friendlier names: a
/// missing or damaged one is an empty one, the other two are required.
fn read_table(dir: &Path) -> Result<Table, String> {
    let bytes = |file: StorageFile| read_file(file, dir, RETRY_AFTER);
    let entries = bytes(StorageFile::ConfigEntries).and_then(|b| read_config_entries(&b)).map_err(|e| e.to_string())?;
    let entities: Vec<Entity> =
        bytes(StorageFile::EntityRegistry).and_then(|b| read_entities(&b)).map_err(|e| e.to_string())?.items;
    let devices: Vec<Device> = bytes(StorageFile::DeviceRegistry)
        .and_then(|b| read_devices(&b))
        .map(|records| records.items)
        .unwrap_or_else(|e: FileError| {
            tracing::debug!("hass: no device names: {e}");
            Vec::new()
        });
    let cameras: Vec<Candidate> = candidates(&entries.items, &entities, &devices);
    Ok(Table::build(cameras))
}

#[cfg(test)]
#[path = "index_tests.rs"]
mod tests;
