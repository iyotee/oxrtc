//! The private files of speech (F12C3): a directory of this process alone,
//! readable by its user only, and files in it under names of this module's own,
//! removed when their owner is dropped. A phrase reaches FFmpeg as the content
//! of such a file, never as a piece of a command line or of a filter's syntax.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

/// How often a file another process still holds open is tried again, and for
/// how long (a player killed a moment ago).
const RETRY: Duration = Duration::from_millis(250);
const RETRIES: u32 = 40;
/// Names tried before a directory is given up.
const ATTEMPTS: u32 = 16;

static NEXT: AtomicU64 = AtomicU64::new(0);

/// A directory made for this process, removed with it.
#[derive(Debug)]
pub struct PrivateDir {
    path: PathBuf,
}

fn builder() -> std::fs::DirBuilder {
    #[cfg(unix)]
    let builder = {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = std::fs::DirBuilder::new();
        builder.mode(0o700);
        builder
    };
    #[cfg(not(unix))]
    let builder = std::fs::DirBuilder::new();
    builder
}

impl PrivateDir {
    /// A new directory inside `parent`. It never takes over one that exists:
    /// another user of a shared temporary directory cannot hand one in.
    ///
    /// # Errors
    ///
    /// The directory cannot be made.
    pub fn new(parent: &Path) -> std::io::Result<Self> {
        let mut last = std::io::Error::other("no name left");
        for _ in 0..ATTEMPTS {
            let nanos = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = parent.join(format!("oxrtc-speech-{}-{nanos:x}-{n}", std::process::id()));
            match builder().create(&path) {
                // Canonical, so that the player's file policy compares like with like.
                Ok(()) => return Ok(Self { path: path.canonicalize()? }),
                Err(error) => last = error,
            }
        }
        Err(last)
    }

    /// Where it is.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// A new file holding `bytes`, named `s<number>.<extension>`, readable by
    /// this user alone.
    ///
    /// # Errors
    ///
    /// The file cannot be written; nothing is left.
    pub fn write(&self, bytes: &[u8], extension: &str) -> std::io::Result<TempFile> {
        let extension: String = extension.chars().filter(char::is_ascii_alphanumeric).take(8).collect();
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("s{n}.{extension}");
        let path = self.path.join(&name);
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&path)?;
        let file_guard = TempFile { path, name };
        file.write_all(bytes)?;
        Ok(file_guard)
    }
}

impl Drop for PrivateDir {
    fn drop(&mut self) {
        // Only what this module wrote is in it.
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// One file of a [`PrivateDir`], removed when this is dropped.
#[derive(Debug)]
pub struct TempFile {
    path: PathBuf,
    name: String,
}

impl TempFile {
    /// Its full path.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Its name inside the directory: `s<number>.<extension>`, nothing a
    /// filter's syntax reads.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let gone = |path: &Path| match std::fs::remove_file(path) {
            Ok(()) => true,
            Err(error) => error.kind() == std::io::ErrorKind::NotFound,
        };
        if gone(&self.path) {
            return;
        }
        // Windows keeps a file a process has open: try again once it has gone.
        let path = std::mem::take(&mut self.path);
        let retry = move || {
            for _ in 0..RETRIES {
                std::thread::sleep(RETRY);
                if gone(&path) {
                    return;
                }
            }
        };
        if let Err(error) = std::thread::Builder::new().name("speech-remove".into()).spawn(retry) {
            tracing::debug!(%error, "talk: a speech file stays until the server stops");
        }
    }
}

#[cfg(test)]
#[path = "tts_files_tests.rs"]
mod tests;
