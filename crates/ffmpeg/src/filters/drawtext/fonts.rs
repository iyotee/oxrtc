//! The fonts a `drawtext` may use: the font files the configuration lists
//! (`ffmpeg.fontfiles`, files or directories), by name. FFmpeg is always
//! given a `fontfile=`, so a confined FFmpeg never needs fontconfig (FFmpeg
//! prints "Fontconfig error: Cannot load default config file" without one,
//! and Landlock's read list holds no `/etc/fonts`); a request names a font
//! of the list and never a path of its own.

use std::path::{Path, PathBuf};

/// Most font files a list of directories adds.
const MAX_FILES: usize = 4096;

/// Deepest directory searched below a listed one.
const MAX_DEPTH: usize = 3;

/// What FreeType loads that matters here.
const EXTENSIONS: [&str; 4] = ["ttf", "otf", "ttc", "otc"];

/// One default per system, as the plan names them, and a few more families
/// of the same systems; the ones that exist are the default list.
const SYSTEM_FONTS: [&str; 9] = [
    "C:/Windows/Fonts/arial.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/TTF/DejaVuSans.ttf",
    "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
    "/usr/share/fonts/liberation/LiberationSans-Regular.ttf",
    "/usr/share/fonts/noto/NotoSans-Regular.ttf",
    "/System/Library/Fonts/Helvetica.ttc",
    "/Library/Fonts/Arial.ttf",
];

/// The font files a `drawtext` may name, the first being the default.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FontSet {
    files: Vec<PathBuf>,
    fontconfig: bool,
}

fn is_font(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| EXTENSIONS.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// `text` as a path with forward slashes (FFmpeg reads them on every system).
fn slashed(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// A family or file name reduced to letters and digits, lower case.
fn reduced(text: &str) -> String {
    text.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase()).collect()
}

impl FontSet {
    /// A set of the absolute paths given that name a font file (the files are
    /// not looked at), in order, without repeats.
    pub fn new(files: impl IntoIterator<Item = PathBuf>) -> Self {
        let mut set = Self::default();
        for file in files {
            if file.is_absolute() && is_font(&file) && !set.files.contains(&file) {
                set.files.push(file);
            }
        }
        set
    }

    /// The font files of the entries: a file stays if it is a font, a
    /// directory adds the fonts below it (sorted, symbolic links not
    /// followed, [`MAX_FILES`] at most).
    pub fn discover(entries: &[PathBuf]) -> Self {
        let mut found = Vec::new();
        for entry in entries {
            if found.len() >= MAX_FILES {
                break;
            }
            if entry.is_dir() {
                walk(entry, 0, &mut found);
            } else if entry.is_file() {
                found.push(entry.clone());
            }
        }
        Self::new(found)
    }

    /// The system fonts of [`SYSTEM_FONTS`] that exist on this machine.
    pub fn system() -> Self {
        Self::new(SYSTEM_FONTS.iter().map(PathBuf::from).filter(|p| p.is_file()))
    }

    /// Whether a family that no listed file matches goes to FFmpeg as `font=`
    /// (fontconfig finds it). Off, such a family is refused; on is for an
    /// FFmpeg that is not confined.
    #[must_use]
    pub fn with_fontconfig(mut self, allowed: bool) -> Self {
        self.fontconfig = allowed;
        self
    }

    /// Whether fontconfig is allowed.
    pub fn fontconfig(&self) -> bool {
        self.fontconfig
    }

    /// The files, the default first.
    pub fn files(&self) -> &[PathBuf] {
        &self.files
    }

    /// The font used when a request names none.
    pub fn default_file(&self) -> Option<&Path> {
        self.files.first().map(PathBuf::as_path)
    }

    /// The names a request may give for a file: its file name, for the error
    /// that says what is available.
    pub fn names(&self) -> Vec<String> {
        self.files.iter().filter_map(|f| f.file_name()?.to_str().map(str::to_owned)).collect()
    }

    /// The listed file a `fontfile=` value names: its whole path (as listed)
    /// or its file name or its name without the extension, in any case.
    pub(super) fn file(&self, name: &str) -> Option<&Path> {
        let wanted = name.replace('\\', "/");
        self.files
            .iter()
            .find(|file| {
                let listed = slashed(file);
                let whole = if cfg!(windows) { listed.eq_ignore_ascii_case(&wanted) } else { listed == wanted };
                let stem = file.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                let base = file.file_name().and_then(|s| s.to_str()).unwrap_or("");
                whole || base.eq_ignore_ascii_case(&wanted) || stem.eq_ignore_ascii_case(&wanted)
            })
            .map(PathBuf::as_path)
    }

    /// The listed file a family name (`font=`) matches: the file name without
    /// its extension, compared on letters and digits (`DejaVu Sans` matches
    /// `DejaVuSans.ttf`).
    pub(super) fn family(&self, family: &str) -> Option<&Path> {
        let wanted = reduced(family);
        self.files
            .iter()
            .find(|file| {
                !wanted.is_empty() && file.file_stem().and_then(|s| s.to_str()).is_some_and(|s| reduced(s) == wanted)
            })
            .map(PathBuf::as_path)
    }

    /// A path as FFmpeg is given it (forward slashes).
    pub(super) fn argument(path: &Path) -> String {
        slashed(path)
    }
}

fn walk(dir: &Path, depth: usize, found: &mut Vec<PathBuf>) {
    let Ok(read) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = read.filter_map(Result::ok).collect();
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        if found.len() >= MAX_FILES {
            return;
        }
        let Ok(kind) = entry.file_type() else { continue };
        let path = entry.path();
        if kind.is_symlink() {
            continue;
        }
        if kind.is_dir() && depth < MAX_DEPTH {
            walk(&path, depth + 1, found);
        } else if kind.is_file() && is_font(&path) {
            found.push(path);
        }
    }
}

#[cfg(test)]
#[path = "fonts_tests.rs"]
mod tests;
