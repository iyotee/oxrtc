//! The media files an `ffmpeg:` source may be made from, listed for the web
//! interface (`GET /api/ffmpeg/files`, F16 FFAPI2): a bounded walk under the
//! roots `ffmpeg.allow_files` names. Nothing is read from a file - its name,
//! its size and its date only - and nothing outside a root is shown: a link
//! is followed only when its target lies under the root it was found in.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The extensions listed (lower case): what FFmpeg plays as a camera's stand-in.
pub const EXTENSIONS: &[&str] =
    &["mp4", "mkv", "mov", "avi", "ts", "m4v", "webm", "mp3", "wav", "flac", "ogg", "opus", "aac", "m3u8"];
/// Directories below a root that are walked (a root's own files are depth 0).
pub const MAX_DEPTH: usize = 3;
/// Files listed, all roots together.
pub const MAX_ENTRIES: usize = 1000;
/// The longest the walk runs; what it found is listed.
pub const WALK_LIMIT: Duration = Duration::from_secs(2);
/// Directories read, all roots together (a tree of empty directories is a walk).
const MAX_DIRECTORIES: usize = 10_000;

/// One file: `GET /api/ffmpeg/files`'s `name`, `info` and `url`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaFile {
    /// Its path below the root it was found in, `/` between the parts.
    pub name: String,
    /// `12.3 MiB, 2026-11-30 14:02` (UTC).
    pub info: String,
    /// `ffmpeg:/media/clip.mp4`.
    pub url: String,
}

/// The media files under `roots`, by name, at most [`MAX_ENTRIES`], stopping at
/// [`WALK_LIMIT`]. Blocks: the caller runs it where blocking is allowed. A root
/// that does not exist or cannot be read lists nothing.
#[must_use]
pub fn list(roots: &[PathBuf]) -> Vec<MediaFile> {
    let started = Instant::now();
    let mut walk = Walk { started, files: Vec::new(), directories: 0 };
    for root in roots {
        if walk.done() {
            break;
        }
        let Ok(canonical) = fs::canonicalize(root) else { continue };
        if canonical.is_file() {
            let name = canonical.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            walk.add(&name, &canonical);
        } else {
            walk.directory(&canonical, &canonical, "", 0);
        }
    }
    let mut files = walk.files;
    files.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.name.cmp(&b.name)));
    files
}

struct Walk {
    started: Instant,
    files: Vec<MediaFile>,
    directories: usize,
}

impl Walk {
    fn done(&self) -> bool {
        self.files.len() >= MAX_ENTRIES || self.directories >= MAX_DIRECTORIES || self.started.elapsed() >= WALK_LIMIT
    }

    /// Lists `directory` (found under `root`; `prefix` is its path below it).
    fn directory(&mut self, root: &Path, directory: &Path, prefix: &str, depth: usize) {
        self.directories += 1;
        let Ok(entries) = fs::read_dir(directory) else { return };
        let mut subdirectories = Vec::new();
        for entry in entries.flatten() {
            if self.done() {
                return;
            }
            let path = entry.path();
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else { continue };
            // A link counts only when its target is under the root.
            let target = match entry.file_type() {
                Ok(kind) if kind.is_symlink() => match fs::canonicalize(&path) {
                    Ok(target) if crate::paths::contains(root, &target, cfg!(windows)) => target,
                    _ => continue,
                },
                Ok(_) => path.clone(),
                Err(_) => continue,
            };
            let below = if prefix.is_empty() { name } else { format!("{prefix}/{name}") };
            if target.is_dir() {
                if depth < MAX_DEPTH {
                    subdirectories.push((below, path));
                }
            } else {
                self.add(&below, &path);
            }
        }
        subdirectories.sort();
        for (below, path) in subdirectories {
            if self.done() {
                return;
            }
            self.directory(root, &path, &below, depth + 1);
        }
    }

    /// Adds `path` (shown as `name`) when it is a media file whose names can be a source.
    fn add(&mut self, name: &str, path: &Path) {
        let extension = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
        if !extension.as_deref().is_some_and(|e| EXTENSIONS.contains(&e)) {
            return;
        }
        let Ok(meta) = fs::metadata(path) else { return };
        if !meta.is_file() {
            return;
        }
        let Some(url) = source_of(path) else { return };
        let when = meta.modified().ok().map(date).unwrap_or_default();
        let info = if when.is_empty() { size(meta.len()) } else { format!("{}, {when}", size(meta.len())) };
        self.files.push(MediaFile { name: name.to_owned(), info, url });
    }
}

/// `path` as a source text, `None` when its text could not be one: a `#` or a
/// control character would be read as a parameter or break the line.
fn source_of(path: &Path) -> Option<String> {
    let text = plain(path);
    if text.chars().any(|c| c.is_control() || c == '#') || text.starts_with('-') {
        return None;
    }
    Some(format!("ffmpeg:{text}"))
}

/// A path with `/` between its parts and without Windows' `\\?\` prefix.
fn plain(path: &Path) -> String {
    crate::paths::plain(path.to_path_buf()).to_string_lossy().replace('\\', "/")
}

/// `512 B`, `3.4 KiB`, `12.3 MiB`, `1.5 GiB`.
fn size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KiB", "MiB", "GiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    let name = UNITS.get(unit).copied().unwrap_or("GiB");
    if unit == 0 { format!("{bytes} B") } else { format!("{value:.1} {name}") }
}

/// `2026-11-30 14:02`, UTC.
fn date(time: SystemTime) -> String {
    let Ok(since) = time.duration_since(UNIX_EPOCH) else { return String::new() };
    let seconds = i64::try_from(since.as_secs()).unwrap_or(i64::MAX / 2);
    let (year, month, day) = civil(seconds.div_euclid(86_400));
    let minute_of_day = seconds.rem_euclid(86_400) / 60;
    format!("{year:04}-{month:02}-{day:02} {:02}:{:02}", minute_of_day / 60, minute_of_day % 60)
}

/// The proleptic Gregorian date of a day count from 1970-01-01.
fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_part = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_part + 2) / 5 + 1;
    let month = if month_part < 10 { month_part + 3 } else { month_part - 9 };
    (year_of_era + era * 400 + i64::from(month <= 2), month, day)
}

#[cfg(test)]
mod tests;
