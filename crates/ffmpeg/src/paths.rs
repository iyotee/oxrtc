//! The file an `ffmpeg:` source may read (F16 FFIN3): a path the operator or
//! an API caller wrote, checked against the roots of `ffmpeg.allow_files`
//! before any FFmpeg starts, and handed to FFmpeg as `file:<canonical path>`
//! so that nothing in it parses as an option or a protocol.
//!
//! The same rules serve the sounds of `talk.media_dirs` ([`crate::play_input`]
//! resolves its paths through [`resolve_under`]): one implementation of "is
//! this file under that directory", not two that drift.
//!
//! What is refused, in the order it is looked at:
//!
//! - text that is empty, longer than [`MAX_PATH_BYTES`], holds a control
//!   character, or starts with `-` (an option, whatever the path under it);
//! - on Windows, the forms that name more than a file: `\\?\` and `\\.\`
//!   prefixes, UNC shares, NTFS alternate streams (`clip.mp4:x`), reserved
//!   device names (`CON`, `NUL`, `COM1`...), names ending in a dot or a space,
//!   8.3 short names (`MEDIA~1`) and wildcard characters;
//! - a path that does not resolve (symbolic links followed, `..` removed) to a
//!   regular file under one root, compared without regard to case on Windows.
//!
//! [`ReadFile::recheck`] resolves the path again just before FFmpeg starts: a
//! link swapped between the check and the run is caught there.

use std::fmt;
use std::path::{Component, Path, PathBuf};

use thiserror::Error;

/// The longest path accepted, in bytes (the repository's `MAX_SPEC_LEN`).
pub const MAX_PATH_BYTES: usize = 4096;

/// Why a path is refused. The text is for the caller of the request.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PathError {
    /// Nothing, or only blanks.
    #[error("no path")]
    Empty,
    /// Longer than [`MAX_PATH_BYTES`].
    #[error("the path is {0} bytes long, the limit is {MAX_PATH_BYTES}")]
    TooLong(usize),
    /// A control character (a newline, a NUL, an escape).
    #[error("the path holds a control character")]
    Control,
    /// Starts with `-`: FFmpeg would read it as an option.
    #[error("a path that starts with '-' is not read: write it in full (/media/-a.mp4)")]
    Option,
    /// A Windows form that names more than a file.
    #[error("{0}: not read")]
    Form(&'static str),
    /// `ffmpeg.allow_files` names no root.
    #[error("file input is off: set ffmpeg.allow_files in the configuration file")]
    FilesOff,
    /// Resolves to somewhere that is not under a root.
    #[error("not a file under ffmpeg.allow_files")]
    Outside,
    /// No such file.
    #[error("no such file")]
    NotFound,
    /// A directory, a device, a pipe.
    #[error("not a regular file")]
    NotAFile,
    /// The path no longer resolves to what was checked.
    #[error("the file is no longer the one that was checked")]
    Changed,
}

/// A file checked against the roots: its canonical path.
#[derive(Clone, PartialEq, Eq)]
pub struct ReadFile {
    path: PathBuf,
    argument: String,
}

impl fmt::Debug for ReadFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReadFile").field("path", &self.path).finish()
    }
}

impl ReadFile {
    /// The canonical path, no `\\?\` prefix.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// What follows `-i`: `file:` and the canonical absolute path. Never
    /// starts with `-`, and no scheme but `file` can be read out of it.
    #[must_use]
    pub fn argument(&self) -> &str {
        &self.argument
    }

    /// Resolves the path again against `roots`, just before FFmpeg starts.
    ///
    /// # Errors
    ///
    /// [`PathError::Changed`] when it no longer resolves to the same file, or
    /// why the path is refused now.
    pub fn recheck(&self, roots: &[PathBuf]) -> Result<(), PathError> {
        let text = self.path.to_str().ok_or(PathError::Form("a path that is not text"))?;
        match resolve_under(text, roots) {
            Ok(path) if path == self.path => Ok(()),
            Ok(_) => Err(PathError::Changed),
            Err(PathError::NotFound | PathError::Outside) => Err(PathError::Changed),
            Err(other) => Err(other),
        }
    }
}

/// Checks `text` against `roots` (`ffmpeg.allow_files`): a relative name is
/// read under the first root that has it.
///
/// Reaches the file system (`canonicalize`): call it from a thread that may
/// block.
///
/// # Errors
///
/// Why the path is refused; nothing has been started.
pub fn check_file(text: &str, roots: &[PathBuf]) -> Result<ReadFile, PathError> {
    check_file_as(text, roots, cfg!(windows))
}

/// [`check_file`] with the platform's rules named, for the tests.
pub(crate) fn check_file_as(text: &str, roots: &[PathBuf], windows: bool) -> Result<ReadFile, PathError> {
    check_text(text, windows)?;
    if roots.is_empty() {
        return Err(PathError::FilesOff);
    }
    let path = resolve_under(text, roots)?;
    let metadata = std::fs::metadata(&path).map_err(|_| PathError::NotFound)?;
    if !metadata.is_file() {
        return Err(PathError::NotAFile);
    }
    let argument = format!("file:{}", path.to_str().ok_or(PathError::Form("a path that is not text"))?);
    Ok(ReadFile { path, argument })
}

/// What can be refused from the text alone.
pub(crate) fn check_text(text: &str, windows: bool) -> Result<(), PathError> {
    if text.len() > MAX_PATH_BYTES {
        return Err(PathError::TooLong(text.len()));
    }
    if text.chars().any(char::is_control) {
        return Err(PathError::Control);
    }
    if text.trim().is_empty() {
        return Err(PathError::Empty);
    }
    if text.starts_with('-') {
        return Err(PathError::Option);
    }
    if windows { windows_form(text) } else { Ok(()) }
}

/// The names Windows gives a device whatever the extension.
const RESERVED: [&str; 10] =
    ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$", "CLOCK$", "KEYBD$", "SCREEN$", "POINTER$"];

fn reserved(stem: &str) -> bool {
    let stem = stem.trim_end_matches([' ', '.']);
    let upper = stem.to_ascii_uppercase();
    if RESERVED.contains(&upper.as_str()) {
        return true;
    }
    // COM1 to COM9 and LPT1 to LPT9 (and the superscript digits Windows reads as them).
    let numbered = upper.strip_prefix("COM").or_else(|| upper.strip_prefix("LPT"));
    numbered.is_some_and(|n| matches!(n.chars().collect::<Vec<_>>().as_slice(), [d] if d.is_ascii_digit() || matches!(d, '\u{b9}' | '\u{b2}' | '\u{b3}')))
}

/// An 8.3 short name: a `~` and digits before the extension.
fn short_name(component: &str) -> bool {
    let stem = component.split('.').next().unwrap_or_default();
    stem.rsplit_once('~').is_some_and(|(before, digits)| {
        !before.is_empty() && !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
    })
}

fn windows_form(text: &str) -> Result<(), PathError> {
    let slashed = text.replace('\\', "/");
    if ["//?/", "//./"].iter().any(|prefix| slashed.starts_with(prefix)) {
        return Err(PathError::Form("a \\\\?\\ or \\\\.\\ path"));
    }
    if slashed.starts_with("//") {
        return Err(PathError::Form("a network path (UNC)"));
    }
    // One drive letter and its colon, then no colon at all (an alternate data stream).
    let rest = match slashed.as_bytes() {
        [letter, b':', ..] if letter.is_ascii_alphabetic() => slashed.get(2..).unwrap_or_default(),
        _ => slashed.as_str(),
    };
    if rest.contains(':') {
        return Err(PathError::Form("a colon in a name (an NTFS alternate data stream)"));
    }
    if rest.contains(['<', '>', '"', '|', '?', '*']) {
        return Err(PathError::Form("a wildcard or reserved character"));
    }
    for component in rest.split('/').filter(|c| !c.is_empty() && *c != "." && *c != "..") {
        if component.ends_with(['.', ' ']) {
            return Err(PathError::Form("a name that ends in a dot or a space"));
        }
        if reserved(component.split('.').next().unwrap_or_default()) {
            return Err(PathError::Form("a reserved device name (CON, NUL, COM1...)"));
        }
        if short_name(component) {
            return Err(PathError::Form("an 8.3 short name (MEDIA~1)"));
        }
    }
    Ok(())
}

/// The canonical path `text` names under one of `roots`: a relative name is
/// tried under each root in turn. Symbolic links are followed and `..` removed
/// before the comparison; a path that resolves outside every root is
/// [`PathError::Outside`].
pub(crate) fn resolve_under(text: &str, roots: &[PathBuf]) -> Result<PathBuf, PathError> {
    resolve_under_as(text, roots, cfg!(windows))
}

pub(crate) fn resolve_under_as(text: &str, roots: &[PathBuf], fold: bool) -> Result<PathBuf, PathError> {
    let given = Path::new(text);
    let roots: Vec<PathBuf> = roots.iter().filter_map(|root| std::fs::canonicalize(root).ok().map(plain)).collect();
    let candidates: Vec<PathBuf> =
        if given.is_absolute() { vec![given.to_owned()] } else { roots.iter().map(|root| root.join(given)).collect() };
    let real = candidates
        .iter()
        .find_map(|candidate| std::fs::canonicalize(candidate).ok().map(plain))
        .ok_or(if roots.is_empty() { PathError::Outside } else { PathError::NotFound })?;
    if roots.iter().any(|root| contains(root, &real, fold)) { Ok(real) } else { Err(PathError::Outside) }
}

/// Whether `path` is `root` or lies beneath it; with `fold`, letters compare
/// without regard to case (a Windows volume).
pub(crate) fn contains(root: &Path, path: &Path, fold: bool) -> bool {
    if !fold {
        return path.starts_with(root);
    }
    let name = |c: Component<'_>| c.as_os_str().to_string_lossy().to_lowercase();
    let mut inside = path.components().map(name);
    root.components().map(name).all(|part| inside.next().is_some_and(|other| other == part))
}

/// A canonical path without Windows' `\\?\` prefix, which FFmpeg's file
/// protocol does not read as the path it names.
pub(crate) fn plain(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{unc}"));
    }
    match text.strip_prefix(r"\\?\") {
        Some(drive) if drive.as_bytes().get(1) == Some(&b':') => PathBuf::from(drive),
        _ => path,
    }
}

#[cfg(test)]
#[path = "paths_tests.rs"]
mod tests;
