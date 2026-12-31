//! The files a YAML read may open: a set of paths below one directory, and
//! nothing else.
//!
//! Paths are text, relative to the set's root, `/`-separated and normalised
//! here ([`join`]): an absolute path, a drive, a `..` that would leave the root
//! and a NUL are refused before anything is opened. [`DiskSet`] then resolves
//! the real path of what it opens and refuses one that is not below the real
//! path of the root, which is what a symlink pointing out looks like. [`MemSet`]
//! is the same set in memory, for the fuzz harness and the tests: no file
//! outside it can be opened because there is none.

use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// The largest file read.
pub const MAX_YAML_FILE_BYTES: usize = 4 * 1024 * 1024;
/// Entries listed from one directory.
pub const MAX_DIR_ENTRIES: usize = 4096;

/// Why a path could not be opened. Carries nothing of any file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SetError {
    /// There is no such file or directory.
    #[error("not found")]
    NotFound,
    /// The path leaves the directory (absolute, `..`, a symlink out).
    #[error("outside the configuration directory")]
    Outside,
    /// The file is larger than [`MAX_YAML_FILE_BYTES`].
    #[error("larger than {MAX_YAML_FILE_BYTES} bytes")]
    TooLarge,
    /// Not a regular file (or not a directory, for a listing).
    #[error("not a regular file")]
    NotRegular,
    /// Any other I/O error (its kind is not worth a word more).
    #[error("cannot be read")]
    Io,
}

/// One name of a directory listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntry {
    /// The name, without its directory.
    pub name: String,
    /// A directory (a link to one inside the root included).
    pub is_dir: bool,
}

/// What tells a path moved: the size and the modification time of a file; for a
/// directory, a sum of the names in it and its modification time. The time alone
/// is not enough: a file added within the same tick of the clock as the last
/// reading (15 ms on Windows) leaves it as it was, and would never be found.
pub type Stamp = (u64, Option<SystemTime>);

/// A set of files below one directory.
pub trait FileSet {
    /// The content of `path` (already normalised by [`join`]), at most
    /// [`MAX_YAML_FILE_BYTES`], with the stamp it had just before it was read.
    fn read(&self, path: &str) -> Result<(Vec<u8>, Stamp), SetError>;
    /// The names inside the directory `path` (`""` is the root), sorted, at
    /// most [`MAX_DIR_ENTRIES`], with the directory's own stamp.
    fn list(&self, path: &str) -> Result<(Vec<DirEntry>, Stamp), SetError>;
}

/// `target`, written in a file that lives in `dir` (`""` for the root), as a
/// normalised path from the root: `.` dropped, `..` resolved, `\` read as `/`.
/// Absolute paths, drives, a `..` past the root, a NUL and an empty path give
/// nothing.
pub fn join(dir: &str, target: &str) -> Option<String> {
    if target.trim().is_empty() || target.contains('\0') || dir.contains('\0') {
        return None;
    }
    let target = target.trim().replace('\\', "/");
    if target.starts_with('/') || target.as_bytes().get(1) == Some(&b':') {
        return None;
    }
    let mut parts: Vec<&str> = dir.split('/').filter(|p| !p.is_empty()).collect();
    for part in target.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    Some(parts.join("/"))
}

/// The directory part of a normalised path (`""` for a file in the root).
pub fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

/// A real directory.
#[derive(Debug, Clone)]
pub struct DiskSet {
    root: PathBuf,
    real_root: PathBuf,
}

impl DiskSet {
    /// The set below `root`; `None` when `root` does not exist.
    pub fn new(root: &Path) -> Option<Self> {
        let real_root = std::fs::canonicalize(root).ok()?;
        Some(Self { root: root.to_path_buf(), real_root })
    }

    /// The path of `path` on disk (not checked: for a stamp).
    pub fn disk_path(&self, path: &str) -> PathBuf {
        path.split('/').filter(|p| !p.is_empty()).fold(self.root.clone(), |acc, part| acc.join(part))
    }

    /// The stamp of `path` now, or none when it is not there.
    pub fn stamp(&self, path: &str) -> Option<Stamp> {
        let path = self.disk_path(path);
        let meta = std::fs::metadata(&path).ok()?;
        Some(if meta.is_dir() { stamp_of_dir(&path, &meta) } else { stamp_of(&meta) })
    }

    /// The real path of `path`, when it is below the real root.
    fn resolve(&self, path: &str) -> Result<PathBuf, SetError> {
        let real = std::fs::canonicalize(self.disk_path(path)).map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => SetError::NotFound,
            _ => SetError::Io,
        })?;
        if real.starts_with(&self.real_root) { Ok(real) } else { Err(SetError::Outside) }
    }
}

fn stamp_of(meta: &std::fs::Metadata) -> Stamp {
    (meta.len(), meta.modified().ok())
}

/// The names are added up, so that the order the system lists them in does not count.
fn stamp_of_dir(real: &Path, meta: &std::fs::Metadata) -> Stamp {
    let names = std::fs::read_dir(real).map_or(0, |items| {
        items.take(MAX_DIR_ENTRIES * 4).flatten().fold(0_u64, |sum, item| {
            let mut hasher = DefaultHasher::new();
            item.file_name().hash(&mut hasher);
            sum.wrapping_add(hasher.finish())
        })
    });
    (names, meta.modified().ok())
}

impl FileSet for DiskSet {
    fn read(&self, path: &str) -> Result<(Vec<u8>, Stamp), SetError> {
        let real = self.resolve(path)?;
        // A directory cannot be opened as a file on every system: ask first.
        if !std::fs::metadata(&real).map_err(|_| SetError::Io)?.is_file() {
            return Err(SetError::NotRegular);
        }
        let file = std::fs::File::open(&real).map_err(|_| SetError::Io)?;
        let meta = file.metadata().map_err(|_| SetError::Io)?;
        if !meta.is_file() {
            return Err(SetError::NotRegular);
        }
        let stamp = stamp_of(&meta);
        let mut bytes = Vec::new();
        file.take(MAX_YAML_FILE_BYTES as u64 + 1).read_to_end(&mut bytes).map_err(|_| SetError::Io)?;
        if bytes.len() > MAX_YAML_FILE_BYTES {
            return Err(SetError::TooLarge);
        }
        Ok((bytes, stamp))
    }

    fn list(&self, path: &str) -> Result<(Vec<DirEntry>, Stamp), SetError> {
        let real = self.resolve(path)?;
        let meta = std::fs::metadata(&real).map_err(|_| SetError::Io)?;
        if !meta.is_dir() {
            return Err(SetError::NotRegular);
        }
        let stamp = stamp_of_dir(&real, &meta);
        let mut out = Vec::new();
        for item in std::fs::read_dir(&real).map_err(|_| SetError::Io)?.take(MAX_DIR_ENTRIES * 4) {
            let Ok(item) = item else { continue };
            let Ok(name) = item.file_name().into_string() else { continue };
            // A link is followed only when its target is still inside the root.
            let child = if path.is_empty() { name.clone() } else { format!("{path}/{name}") };
            let Ok(target) = self.resolve(&child) else { continue };
            let Ok(meta) = std::fs::metadata(&target) else { continue };
            out.push(DirEntry { name, is_dir: meta.is_dir() });
            if out.len() >= MAX_DIR_ENTRIES {
                break;
            }
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok((out, stamp))
    }
}

/// Files held in memory, by normalised path.
#[derive(Debug, Clone, Default)]
pub struct MemSet {
    files: BTreeMap<String, Vec<u8>>,
}

impl MemSet {
    /// An empty set.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a file.
    #[must_use]
    pub fn with(mut self, path: &str, content: &[u8]) -> Self {
        self.files.insert(path.to_owned(), content.to_vec());
        self
    }
}

impl FileSet for MemSet {
    fn read(&self, path: &str) -> Result<(Vec<u8>, Stamp), SetError> {
        let bytes = self.files.get(path).ok_or(SetError::NotFound)?;
        if bytes.len() > MAX_YAML_FILE_BYTES {
            return Err(SetError::TooLarge);
        }
        Ok((bytes.clone(), (bytes.len() as u64, None)))
    }

    fn list(&self, path: &str) -> Result<(Vec<DirEntry>, Stamp), SetError> {
        let prefix = if path.is_empty() { String::new() } else { format!("{path}/") };
        let mut seen: BTreeMap<String, bool> = BTreeMap::new();
        for key in self.files.keys().filter_map(|key| key.strip_prefix(prefix.as_str())) {
            match key.split_once('/') {
                Some((dir, _)) => {
                    seen.insert(dir.to_owned(), true);
                }
                None => {
                    seen.insert(key.to_owned(), false);
                }
            }
        }
        if seen.is_empty() && !path.is_empty() {
            return Err(SetError::NotFound);
        }
        Ok((seen.into_iter().map(|(name, is_dir)| DirEntry { name, is_dir }).collect(), (0, None)))
    }
}

#[cfg(test)]
#[path = "yaml_set_tests.rs"]
mod tests;
