//! Looking through a recording tree, within bounds: so many directories deep,
//! so many entries in all, one directory open at a time. A link (a symbolic
//! link, or on Windows a junction) is never followed, whatever it points to:
//! only the root may be one, which the operator named. An entry that cannot be
//! read is counted and passed over.
//!
//! Windows paths over 260 characters need nothing here: the standard library
//! opens them in their `\\?\` form, and no part of a path made by a
//! [`PathTemplate`] is `.` or `..`, which that form would not resolve.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use jiff::tz::TimeZone;

use crate::codec::SegmentName;
use crate::template::{PathTemplate, TemplateError};

/// Most parts of a segment's path below the root, its file name included.
pub const MAX_DEPTH: usize = 8;

/// Most entries one walk looks at.
pub const MAX_ENTRIES: usize = 1_000_000;

/// The bounds of a walk.
#[derive(Debug, Clone, Copy)]
pub struct WalkLimits {
    /// Most parts of a file's path below the root.
    pub depth: usize,
    /// Most entries looked at.
    pub entries: usize,
}

impl Default for WalkLimits {
    fn default() -> Self {
        Self { depth: MAX_DEPTH, entries: MAX_ENTRIES }
    }
}

/// What a walk passed over.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct WalkStats {
    /// Entries looked at.
    pub entries: usize,
    /// Directories or entries that could not be read.
    pub errors: usize,
    /// Links, which are not followed.
    pub links: usize,
    /// Directories below the deepest looked into.
    pub too_deep: usize,
    /// Whether the walk stopped at its most entries: the tree holds more.
    pub full: bool,
}

/// A segment found on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// Where it is.
    pub path: PathBuf,
    /// What its path says of it.
    pub name: SegmentName,
}

/// The entry of `dir` that this file system takes `name` for though it is
/// written otherwise: another case of it, on a system that has none. A stream
/// whose directory is such a twin would write into another's.
pub fn case_twin(dir: &Path, name: &str) -> std::io::Result<Option<String>> {
    match std::fs::symlink_metadata(dir.join(name)) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
        Ok(_) => {}
    }
    let mut twin = None;
    for entry in std::fs::read_dir(dir)?.take(MAX_ENTRIES) {
        let Ok(entry) = entry?.file_name().into_string() else { continue };
        if entry == name {
            return Ok(None);
        }
        if entry.eq_ignore_ascii_case(name) {
            twin = Some(entry);
        }
    }
    Ok(twin)
}

/// Gives `file` every regular file under `root/dirs`. A tree that is not there
/// holds nothing.
pub fn walk(root: &Path, dirs: &[String], limits: WalkLimits, file: &mut dyn FnMut(PathBuf)) -> WalkStats {
    walk_entries(root, dirs, limits, &mut |entry| file(entry.path()))
}

/// [`walk()`], handing over the directory's own entry, whose metadata costs no
/// further call on Windows.
pub(crate) fn walk_entries(
    root: &Path,
    dirs: &[String],
    limits: WalkLimits,
    file: &mut dyn FnMut(&std::fs::DirEntry),
) -> WalkStats {
    let mut stats = WalkStats::default();
    let mut start = root.to_path_buf();
    for dir in dirs {
        // Another stream's directory in another case is not this one's.
        match case_twin(&start, dir) {
            Ok(Some(_)) => return stats,
            Ok(None) => start.push(dir),
            Err(e) => {
                stats.errors += usize::from(e.kind() != ErrorKind::NotFound);
                return stats;
            }
        }
        match std::fs::symlink_metadata(&start) {
            Ok(found) if found.is_dir() => {}
            Ok(found) => {
                stats.links += usize::from(found.file_type().is_symlink());
                return stats;
            }
            Err(e) => {
                stats.errors += usize::from(e.kind() != ErrorKind::NotFound);
                return stats;
            }
        }
    }

    let mut open = vec![(start, dirs.len())];
    while let Some((dir, depth)) = open.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) => {
                // A root not yet made holds nothing.
                stats.errors += usize::from(e.kind() != ErrorKind::NotFound);
                continue;
            }
        };
        for entry in entries {
            if stats.entries >= limits.entries {
                stats.full = true;
                return stats;
            }
            stats.entries += 1;
            let Ok((entry, kind)) = entry.and_then(|entry| entry.file_type().map(|kind| (entry, kind))) else {
                stats.errors += 1;
                continue;
            };
            if kind.is_symlink() {
                stats.links += 1;
            } else if kind.is_dir() {
                // Its files would be two parts below `depth`.
                if depth + 2 <= limits.depth {
                    open.push((entry.path(), depth + 1));
                } else {
                    stats.too_deep += 1;
                }
            } else if kind.is_file() && depth < limits.depth {
                file(&entry);
            }
        }
    }
    stats
}

impl PathTemplate {
    /// The segments of `stream`, or of every stream, that are on disk under
    /// this template, oldest first.
    pub fn segments(
        &self,
        stream: Option<&str>,
        zone: &TimeZone,
        limits: WalkLimits,
    ) -> Result<(Vec<Found>, WalkStats), TemplateError> {
        let dirs = match stream {
            Some(stream) => self.stream_dirs(stream)?,
            None => Vec::new(),
        };
        let mut found = Vec::new();
        let stats = walk(self.root(), &dirs, limits, &mut |path| {
            if let Some(name) = self.decode(&path, zone)
                && stream.is_none_or(|stream| stream == name.stream)
            {
                found.push(Found { path, name });
            }
        });
        found.sort_by(|a, b| (a.name.start, &a.path).cmp(&(b.name.start, &b.path)));
        Ok((found, stats))
    }
}

#[cfg(test)]
#[path = "walk_tests.rs"]
mod tests;
