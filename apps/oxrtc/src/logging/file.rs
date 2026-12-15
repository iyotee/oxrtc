//! The log in a file that cannot grow without bound: what a Windows service
//! writes its lines to (it has no console), and any run that wants a file.
//!
//! One file, and its predecessor: when the next line would take the file past
//! its limit, the file becomes `<name>.1` (the older `.1` is replaced) and a new
//! one is started, so the disk holds at most twice the limit.

use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// A file's size limit: 10 MiB, some 60 thousand lines.
pub const DEFAULT_LIMIT: u64 = 10 * 1024 * 1024;

/// An appending file that rotates itself at a size limit.
#[derive(Debug)]
pub struct RotatingFile {
    path: PathBuf,
    limit: u64,
    file: File,
    written: u64,
}

fn open(path: &Path) -> io::Result<File> {
    OpenOptions::new().create(true).append(true).open(path)
}

impl RotatingFile {
    /// Opens `path` for appending (created if absent); `limit` bytes at most
    /// go into it before it is rotated.
    pub fn open(path: &Path, limit: u64) -> io::Result<Self> {
        let file = open(path)?;
        let written = file.metadata()?.len();
        Ok(Self { path: path.to_owned(), limit: limit.max(1), file, written })
    }

    /// The name the finished file takes: `oxrtc.log` becomes `oxrtc.log.1`.
    pub fn previous(path: &Path) -> PathBuf {
        let mut name: OsString = path.as_os_str().to_owned();
        name.push(".1");
        PathBuf::from(name)
    }

    fn rotate(&mut self) -> io::Result<()> {
        self.file.flush()?;
        let previous = Self::previous(&self.path);
        // Windows does not rename over a file.
        match std::fs::remove_file(&previous) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        std::fs::rename(&self.path, &previous)?;
        self.file = open(&self.path)?;
        self.written = 0;
        Ok(())
    }
}

impl Write for RotatingFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let size = u64::try_from(buf.len()).unwrap_or(u64::MAX);
        if self.written > 0 && self.written.saturating_add(size) > self.limit {
            // A file that cannot be rotated (a reader holds the old one open
            // on Windows) goes on growing rather than losing the line.
            let _ = self.rotate();
        }
        self.file.write_all(buf)?;
        self.written = self.written.saturating_add(size);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap_or_default()
    }

    #[test]
    fn lines_append_to_the_file_of_an_earlier_run() {
        let directory = tempfile_dir("append");
        let path = directory.join("oxrtc.log");
        std::fs::write(&path, "old\n").unwrap();
        let mut log = RotatingFile::open(&path, 1024).unwrap();
        log.write_all(b"new\n").unwrap();
        drop(log);
        assert_eq!(read(&path), "old\nnew\n");
    }

    #[test]
    fn a_file_past_its_limit_becomes_the_previous_one_and_the_disk_holds_two_at_most() {
        let directory = tempfile_dir("rotate");
        let path = directory.join("oxrtc.log");
        let mut log = RotatingFile::open(&path, 10).unwrap();
        for line in ["aaaa\n", "bbbb\n", "cccc\n", "dddd\n", "eeee\n"] {
            log.write_all(line.as_bytes()).unwrap();
        }
        drop(log);
        // 10 bytes at most a file: two lines each, the third in a new one.
        assert_eq!(read(&path), "eeee\n");
        assert_eq!(read(&RotatingFile::previous(&path)), "cccc\ndddd\n");
        assert_eq!(std::fs::read_dir(&directory).unwrap().count(), 2);
    }

    #[test]
    fn a_line_longer_than_the_limit_is_kept_whole_in_a_file_of_its_own() {
        let directory = tempfile_dir("long");
        let path = directory.join("oxrtc.log");
        let mut log = RotatingFile::open(&path, 4).unwrap();
        log.write_all(b"x\n").unwrap();
        log.write_all(b"a very long line\n").unwrap();
        log.write_all(b"y\n").unwrap();
        drop(log);
        assert_eq!(read(&RotatingFile::previous(&path)), "a very long line\n");
        assert_eq!(read(&path), "y\n");
    }

    #[test]
    fn the_previous_file_is_named_beside_the_log() {
        assert_eq!(RotatingFile::previous(Path::new("C:/x/oxrtc.log")), PathBuf::from("C:/x/oxrtc.log.1"));
    }

    #[test]
    fn a_directory_that_is_not_there_is_an_error_not_a_crash() {
        assert!(RotatingFile::open(Path::new("/no/such/directory/oxrtc.log"), 10).is_err());
    }

    fn tempfile_dir(name: &str) -> PathBuf {
        let directory = std::env::temp_dir().join(format!("oxrtc-log-file-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
        directory
    }
}
