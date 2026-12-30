//! The log in a file that cannot grow without bound (F22LG3).
//!
//! Opened for append and created with mode 0640 on Unix; on Windows with
//! share-delete, so that a log shipper can read it and a rotating tool can
//! rename it while it is open. The directory is made when missing (one level).
//! A file that cannot be opened is an error that names the path: the server
//! refuses to start on it (MediaMTX does; go2rtc silently keeps no file).
//!
//! Rotation is built in, in the writer thread: at the limit the file is
//! renamed up (`oxrtc.log.1`, `.2`, ... as `logrotate` names them, see
//! [`crate::rotation`]) and a new one opened. A rotation that cannot be done
//! (a rename a reader refused on Windows) keeps writing to the current file
//! and says so once a minute. [`Sink::reopen`] opens the path again, for a file
//! that an external tool renamed.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::rotation::{self, MAX_KEEP, Step};
use crate::sink::Sink;

/// How often a problem with the file is said in the log.
const SAY_EVERY: Duration = Duration::from_secs(60);

/// Whether [`FileSink::open`] can open `path`, as far as that can be told
/// without creating or changing anything (`--validate-conf`): a directory, a
/// file that cannot be appended to, or a directory two levels short.
pub fn probe(path: &Path) -> io::Result<()> {
    let missing = |p: &Path| !p.as_os_str().is_empty() && !p.exists();
    match std::fs::metadata(path) {
        // A pipe is left alone: opening one waits for its reader.
        Ok(found) if !found.is_file() && !found.is_dir() => Ok(()),
        Ok(_) => OpenOptions::new().append(true).open(path).map(drop),
        Err(e) if e.kind() == io::ErrorKind::NotFound => match path.parent() {
            _ if path.as_os_str().is_empty() => Err(e),
            Some(parent) if missing(parent) && parent.parent().is_some_and(missing) => Err(e),
            _ => Ok(()),
        },
        // Windows' `NUL` cannot be measured and can be opened.
        Err(_) => OpenOptions::new().append(true).open(path).map(drop),
    }
    .map_err(|e| with_path(path, &e))
}

/// A file the log appends to, rotated at a size if it is a plain file.
#[derive(Debug)]
pub struct FileSink {
    path: PathBuf,
    /// Bytes at which the file is rotated; 0 never.
    limit: u64,
    keep: u32,
    file: File,
    /// Whether the path names a plain file: a device or a pipe (`/dev/null`,
    /// `/dev/stdout`) is written to and never renamed.
    plain: bool,
    written: u64,
    /// After a refused rotation: the size at which it is tried again.
    retry_at: u64,
    /// Said, and when: at most once a minute.
    said_at: Option<Instant>,
    notice: Option<String>,
}

fn open_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o640);
    // FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE (Rust's default,
    // written down because the rotation depends on it).
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, 7);
    options.open(path)
}

/// Whether an open file is a plain one, and its size. Windows' `NUL` has no
/// metadata to give (`os error 1`): a device, like one that says it is.
fn measure(file: &File) -> (bool, u64) {
    file.metadata().map_or((false, 0), |m| (m.is_file(), m.len()))
}

fn with_path(path: &Path, error: &io::Error) -> io::Error {
    io::Error::new(error.kind(), format!("cannot open the log file {}: {error}", path.display()))
}

impl FileSink {
    /// Opens `path` for appending. `limit` bytes at most go into a file
    /// before it is rotated (0: never); `keep` rotated files are kept, at most
    /// [`MAX_KEEP`].
    pub fn open(path: &Path, limit: u64, keep: u32) -> io::Result<Self> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty() && !p.exists()) {
            // One level: a typo is not a tree of directories.
            std::fs::create_dir(parent).map_err(|e| with_path(path, &e))?;
        }
        let file = open_file(path).map_err(|e| with_path(path, &e))?;
        let (plain, written) = measure(&file);
        Ok(Self {
            plain,
            path: path.to_owned(),
            limit,
            keep: keep.min(MAX_KEEP),
            file,
            written,
            retry_at: 0,
            said_at: None,
            notice: None,
        })
    }

    /// The file's path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Records what the log should say, unless it said something a minute ago.
    fn say(&mut self, text: String) {
        if self.said_at.is_none_or(|at| at.elapsed() >= SAY_EVERY) {
            self.said_at = Some(Instant::now());
            self.notice = Some(text);
        }
    }

    fn rotate(&mut self) -> io::Result<()> {
        self.file.flush()?;
        let present = (1..=self.keep).filter(|i| rotation::name(&self.path, *i).exists()).collect();
        for step in rotation::plan(&present, self.keep) {
            match step {
                Step::Remove(index) => match std::fs::remove_file(rotation::name(&self.path, index)) {
                    Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                    _ => {}
                },
                Step::Rename { from, to } => {
                    match std::fs::rename(rotation::name(&self.path, from), rotation::name(&self.path, to)) {
                        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                        _ => {}
                    }
                }
            }
        }
        self.file = open_file(&self.path)?;
        self.written = 0;
        Ok(())
    }
}

impl FileSink {
    /// Rotates; if it cannot, goes on with the current file and says so.
    fn rotate_or_say(&mut self) {
        let Err(error) = self.rotate() else { return };
        // Writing on to the current file loses nothing.
        self.retry_at = self.written.saturating_add((self.limit / 10).max(4096));
        let path = self.path.display().to_string();
        self.say(format!("cannot rotate the log file {path}, writing on to it: {error}"));
        // The live file was renamed away and the new one could not be
        // opened: try once more, else the old handle takes the line.
        if !self.path.exists()
            && let Ok(file) = open_file(&self.path)
        {
            self.file = file;
            self.written = 0;
        }
    }
}

impl Sink for FileSink {
    fn write_line(&mut self, line: &[u8]) -> io::Result<()> {
        let size = u64::try_from(line.len()).unwrap_or(u64::MAX);
        let due = self.plain
            && self.limit > 0
            && self.written > 0
            && self.written.saturating_add(size) > self.limit
            && self.written >= self.retry_at;
        if due {
            self.rotate_or_say();
        }
        if let Err(error) = self.file.write_all(line) {
            let path = self.path.display().to_string();
            self.say(format!("cannot write to the log file {path}: {error}"));
            return Err(error);
        }
        self.written = self.written.saturating_add(size);
        Ok(())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }

    /// Opens the path again, at the end of whatever file it now names. If it
    /// cannot be opened the old handle stays, so no line is lost.
    fn reopen(&mut self) -> io::Result<()> {
        let file = open_file(&self.path).map_err(|e| with_path(&self.path, &e))?;
        (self.plain, self.written) = measure(&file);
        self.retry_at = 0;
        self.file = file;
        Ok(())
    }

    fn take_notice(&mut self) -> Option<String> {
        self.notice.take()
    }
}

#[cfg(test)]
#[path = "file_tests.rs"]
mod tests;
