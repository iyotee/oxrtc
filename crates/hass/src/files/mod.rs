//! Home Assistant's own files, read for the cameras they name.
//!
//! Only three files are ever opened, and only by name ([`StorageFile`]): the
//! config entries (the camera integrations the operator set up), the entity
//! registry (the `camera.*` entities and their names) and, for a friendlier
//! name, the device registry. The other `.storage` files are never read: the
//! one of the reference installation that holds the marketplace is 4.8 MB and
//! has nothing a camera needs.
//!
//! Everything is bounded ([`MAX_FILE_BYTES`], [`MAX_ENTRIES`],
//! [`MAX_RECORD_BYTES`], [`MAX_JSON_DEPTH`]), unknown fields are ignored, an
//! unknown storage version is warned about once and read on, and a file Home
//! Assistant is replacing by rename is read a second time before giving up.
//! No error ever carries a byte of the file: a stored password cannot reach a
//! log through one.

mod adapters;
mod candidates;
mod config_entries;
mod depth;
mod lenient;
mod model;
mod registry;
mod slug;
mod storage;
mod yaml;
mod yaml_load;
mod yaml_node;
mod yaml_set;

pub use candidates::candidates;
pub use config_entries::{ConfigEntry, read_config_entries};
pub use model::{CameraEntity, Candidate, Kind, Shape};
pub use registry::{Device, Entity, read_devices, read_entities};
pub use slug::{camera_entity_id, slugify};
pub use storage::{Records, StorageFile, read_file};
pub use yaml::yaml_candidates;
pub use yaml_load::{
    LoadError, MAX_FILES, MAX_INCLUDE_DEPTH, MAX_YAML_CAMERAS, ROOT_FILE, RawCamera, SECRETS_FILE, Watched, YamlRead,
    read as read_yaml, read_watching as read_yaml_watching,
};
pub use yaml_node::{MAX_NODES, MAX_TEXT_BYTES, ParseError};
pub use yaml_set::{DirEntry, DiskSet, FileSet, MAX_YAML_FILE_BYTES, MemSet, SetError, Stamp};

/// The largest file read: Home Assistant's own are a few KiB to a few MiB.
pub const MAX_FILE_BYTES: usize = 32 * 1024 * 1024;
/// Config entries kept from one file.
pub const MAX_ENTRIES: usize = 4096;
/// Camera entities kept from the entity registry (a home holds tens of
/// thousands of other entities, which are looked at and dropped).
pub const MAX_CAMERA_ENTITIES: usize = 4096;
/// Devices kept from the device registry.
pub const MAX_DEVICES: usize = 65_536;
/// Records looked at in one array of a file, kept or not.
pub const MAX_SCANNED: usize = 262_144;
/// The largest record parsed: a bigger one is skipped, the rest is read.
pub const MAX_RECORD_BYTES: usize = 1024 * 1024;
/// The deepest nesting of arrays and objects accepted anywhere in a file.
pub const MAX_JSON_DEPTH: usize = 32;
/// The longest name kept from a file (a title, an entity name).
pub const MAX_NAME_BYTES: usize = 256;

/// Why a file was not read. Never holds a byte of the file.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FileError {
    /// The file could not be opened or read (the kind of the I/O error).
    #[error("{file}: cannot be read ({kind})")]
    Io {
        /// The file.
        file: &'static str,
        /// The kind of the I/O error.
        kind: std::io::ErrorKind,
    },
    /// The file is larger than [`MAX_FILE_BYTES`].
    #[error("{file}: larger than {MAX_FILE_BYTES} bytes")]
    TooLarge {
        /// The file.
        file: &'static str,
    },
    /// Not UTF-8 or not JSON (a file being rewritten looks like this).
    #[error("{file}: not valid JSON (line {line}, column {column})")]
    NotJson {
        /// The file.
        file: &'static str,
        /// The line of the error.
        line: usize,
        /// The column of the error.
        column: usize,
    },
    /// Nested deeper than [`MAX_JSON_DEPTH`].
    #[error("{file}: nested deeper than {MAX_JSON_DEPTH} levels")]
    TooDeep {
        /// The file.
        file: &'static str,
    },
    /// Valid JSON, but not the envelope of a storage file for this key.
    #[error("{file}: not a Home Assistant storage file for this key")]
    NotStorage {
        /// The file.
        file: &'static str,
    },
}

#[cfg(test)]
mod candidates_tests;
#[cfg(test)]
mod storage_tests;
