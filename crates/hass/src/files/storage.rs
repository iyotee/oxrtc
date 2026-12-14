//! Home Assistant's `.storage` envelope: `{version, minor_version, key, data}`,
//! and the one array of `data` each file is read for.
//!
//! Reading is streaming: the array is walked element by element and each
//! record is handed over as its own byte range, so a file of sixteen million
//! one-byte records costs time, not memory, and a record over
//! [`MAX_RECORD_BYTES`] is skipped without being built.

use std::borrow::Cow;
use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::Deserialize;
use serde::de::{DeserializeOwned, DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde_json::value::RawValue;

use super::{FileError, MAX_FILE_BYTES, MAX_JSON_DEPTH, MAX_RECORD_BYTES, MAX_SCANNED, depth};

/// The only storage files this crate opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageFile {
    /// `.storage/core.config_entries`: the integrations set up.
    ConfigEntries,
    /// `.storage/core.entity_registry`: the entities and their names.
    EntityRegistry,
    /// `.storage/core.device_registry`: the devices and their names.
    DeviceRegistry,
}

impl StorageFile {
    /// The file's name inside `.storage`.
    pub const fn file_name(self) -> &'static str {
        match self {
            Self::ConfigEntries => "core.config_entries",
            Self::EntityRegistry => "core.entity_registry",
            Self::DeviceRegistry => "core.device_registry",
        }
    }

    /// The path of the file below a Home Assistant configuration directory.
    pub fn path(self, config_dir: &Path) -> PathBuf {
        config_dir.join(".storage").join(self.file_name())
    }

    /// The array of `data` the file is read for.
    const fn array(self) -> &'static str {
        match self {
            Self::ConfigEntries => "entries",
            Self::EntityRegistry => "entities",
            Self::DeviceRegistry => "devices",
        }
    }

    /// The storage version the layout below was written against.
    const KNOWN_VERSION: u64 = 1;

    fn warned(self) -> &'static AtomicBool {
        static ENTRIES: AtomicBool = AtomicBool::new(false);
        static ENTITIES: AtomicBool = AtomicBool::new(false);
        static DEVICES: AtomicBool = AtomicBool::new(false);
        match self {
            Self::ConfigEntries => &ENTRIES,
            Self::EntityRegistry => &ENTITIES,
            Self::DeviceRegistry => &DEVICES,
        }
    }
}

/// What one array of a file held.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Records<T> {
    /// The records read and kept, in file order.
    pub items: Vec<T>,
    /// Records dropped because they were over [`MAX_RECORD_BYTES`] or not the
    /// shape of a `T`.
    pub skipped: usize,
    /// More records existed than were kept or looked at.
    pub truncated: bool,
    /// The file's storage `version`, when it had one.
    pub version: Option<u64>,
}

impl<T> Default for Records<T> {
    fn default() -> Self {
        Self { items: Vec::new(), skipped: 0, truncated: false, version: None }
    }
}

#[derive(Deserialize)]
struct Envelope<'a> {
    #[serde(default)]
    version: Option<u64>,
    #[serde(default)]
    key: Option<String>,
    #[serde(borrow, default)]
    data: Option<&'a RawValue>,
}

/// Reads `file` below `config_dir`, at most [`MAX_FILE_BYTES`] of it. A file
/// that is not complete JSON (Home Assistant replaces a file by rename, but a
/// copy or a network share can show half of one) is read once more after
/// `retry_delay`, and what the second read gives is returned, complete or not.
/// Blocking: call it from a blocking task.
pub fn read_file(file: StorageFile, config_dir: &Path, retry_delay: Duration) -> Result<Vec<u8>, FileError> {
    let first = read_bounded(file, config_dir)?;
    if serde_json::from_slice::<IgnoredAny>(&first).is_ok() {
        return Ok(first);
    }
    std::thread::sleep(retry_delay);
    read_bounded(file, config_dir)
}

fn read_bounded(file: StorageFile, config_dir: &Path) -> Result<Vec<u8>, FileError> {
    let name = file.file_name();
    let io = |e: std::io::Error| FileError::Io { file: name, kind: e.kind() };
    let opened = std::fs::File::open(file.path(config_dir)).map_err(io)?;
    let mut bytes = Vec::new();
    opened.take(MAX_FILE_BYTES as u64 + 1).read_to_end(&mut bytes).map_err(io)?;
    if bytes.len() > MAX_FILE_BYTES {
        return Err(FileError::TooLarge { file: name });
    }
    Ok(bytes)
}

/// The records of `file`'s array in `bytes`, each parsed as a `T`, those
/// `keep` accepts retained up to `max_keep`.
pub(super) fn read_records<T: DeserializeOwned>(
    file: StorageFile,
    bytes: &[u8],
    keep: impl Fn(&T) -> bool,
    max_keep: usize,
) -> Result<Records<T>, FileError> {
    let name = file.file_name();
    if bytes.len() > MAX_FILE_BYTES {
        return Err(FileError::TooLarge { file: name });
    }
    if !depth::within(bytes, MAX_JSON_DEPTH) {
        return Err(FileError::TooDeep { file: name });
    }
    let text =
        std::str::from_utf8(bytes).map_err(|e| FileError::NotJson { file: name, line: 0, column: e.valid_up_to() })?;
    let envelope: Envelope<'_> = serde_json::from_str(text).map_err(|e| classify(name, &e))?;
    if envelope.key.as_deref() != Some(file.file_name()) {
        return Err(FileError::NotStorage { file: name });
    }
    if envelope.version != Some(StorageFile::KNOWN_VERSION) && !file.warned().swap(true, Ordering::Relaxed) {
        tracing::warn!(file = name, "unknown storage version in a Home Assistant file: read as version 1");
    }
    let data = envelope.data.ok_or(FileError::NotStorage { file: name })?;
    let array = PickField(file.array())
        .deserialize(&mut serde_json::Deserializer::from_str(data.get()))
        .map_err(|e| classify(name, &e))?;
    let mut records = match array {
        None => Records::default(),
        Some(array) => {
            let collect = Collect { keep: &keep, max_keep, records: Records::default() };
            collect.deserialize(&mut serde_json::Deserializer::from_str(array.get())).map_err(|e| classify(name, &e))?
        }
    };
    records.version = envelope.version;
    Ok(records)
}

fn classify(file: &'static str, e: &serde_json::Error) -> FileError {
    if e.is_data() {
        FileError::NotStorage { file }
    } else {
        FileError::NotJson { file, line: e.line(), column: e.column() }
    }
}

/// Picks one field out of an object and skips the others without keeping them.
struct PickField<'n>(&'n str);

impl<'de> DeserializeSeed<'de> for PickField<'_> {
    type Value = Option<&'de RawValue>;

    fn deserialize<D: serde::Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for PickField<'_> {
    type Value = Option<&'de RawValue>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("an object")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut found = None;
        while let Some(key) = map.next_key::<Cow<'de, str>>()? {
            if found.is_none() && key == self.0 {
                found = Some(map.next_value::<&'de RawValue>()?);
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        Ok(found)
    }
}

/// Walks an array, parsing and keeping what is wanted.
struct Collect<'k, T, K> {
    keep: &'k K,
    max_keep: usize,
    records: Records<T>,
}

impl<'de, T: DeserializeOwned, K: Fn(&T) -> bool> DeserializeSeed<'de> for Collect<'_, T, K> {
    type Value = Records<T>;

    fn deserialize<D: serde::Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_seq(self)
    }
}

impl<'de, T: DeserializeOwned, K: Fn(&T) -> bool> Visitor<'de> for Collect<'_, T, K> {
    type Value = Records<T>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("an array")
    }

    fn visit_seq<A: SeqAccess<'de>>(mut self, mut seq: A) -> Result<Self::Value, A::Error> {
        let mut scanned = 0usize;
        while let Some(raw) = seq.next_element::<&'de RawValue>()? {
            scanned += 1;
            if scanned > MAX_SCANNED {
                self.records.truncated = true;
                drain(&mut seq)?;
                break;
            }
            if raw.get().len() > MAX_RECORD_BYTES {
                self.records.skipped += 1;
                continue;
            }
            match serde_json::from_str::<T>(raw.get()) {
                Ok(item) if (self.keep)(&item) => {
                    if self.records.items.len() >= self.max_keep {
                        self.records.truncated = true;
                        drain(&mut seq)?;
                        break;
                    }
                    self.records.items.push(item);
                }
                Ok(_) => {}
                Err(_) => self.records.skipped += 1,
            }
        }
        Ok(self.records)
    }
}

/// Walks the rest of an array and drops it: the parser wants the array closed.
fn drain<'de, A: SeqAccess<'de>>(seq: &mut A) -> Result<(), A::Error> {
    while seq.next_element::<IgnoredAny>()?.is_some() {}
    Ok(())
}
