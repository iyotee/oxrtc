//! Where an access token comes from: written in the configuration (or in a
//! spec's `token=`), or read from a file at each connection, the way a Docker
//! or Kubernetes secret is mounted and rotated.
//!
//! A file token is read when a connection is opened, never cached on disk and
//! never held longer than the connection that used it; a rotated secret is
//! picked up by the next connection and a wrong one is not remembered. The
//! path is the one the configuration names, so it can never be aimed by a
//! source an API caller adds; the file is read through that path as the
//! system resolves it (a Kubernetes secret is a chain of links), and what it
//! ends in must be a plain file of at most [`MAX_TOKEN_FILE_BYTES`] bytes, so
//! a device or a pipe named by mistake cannot stall or flood the read.
//!
//! No message carries the token or the file's path: a failure names the key.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Read;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use oxrtc_core::Secret;

use crate::error::HassError;

/// The most a token file may hold: a long-lived access token is about 180
/// characters; a Supervisor token 64.
pub const MAX_TOKEN_FILE_BYTES: usize = 4096;

/// A token, or where to read it.
#[derive(Clone)]
pub enum TokenSource {
    /// Written in the configuration, or in the spec.
    Fixed(Secret),
    /// `hass.token_file`: read at each connection.
    File {
        /// The path the configuration names.
        path: PathBuf,
        /// Whether the "readable by others" warning has been given.
        warned: Arc<AtomicBool>,
    },
}

impl std::fmt::Debug for TokenSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Neither the token nor the path of its file.
        match self {
            Self::Fixed(_) => f.write_str("TokenSource::Fixed(***)"),
            Self::File { .. } => f.write_str("TokenSource::File(..)"),
        }
    }
}

impl From<Secret> for TokenSource {
    fn from(token: Secret) -> Self {
        Self::Fixed(token)
    }
}

impl TokenSource {
    /// A token read from `path` at each connection.
    pub fn file(path: impl Into<PathBuf>) -> Self {
        Self::File { path: path.into(), warned: Arc::new(AtomicBool::new(false)) }
    }

    /// The token as it is now: the written one, or the file's content.
    pub fn read(&self) -> Result<Secret, HassError> {
        match self {
            Self::Fixed(token) => Ok(token.clone()),
            Self::File { path, warned } => read_file(path, warned),
        }
    }

    /// What tells two sources apart in a table, with no token and no path in it
    /// (a hash of the token, or of the file's name).
    pub fn id(&self) -> String {
        let mut hasher = DefaultHasher::new();
        match self {
            Self::Fixed(token) => ("fixed", token.expose()).hash(&mut hasher),
            Self::File { path, .. } => ("file", path).hash(&mut hasher),
        }
        format!("{:016x}", hasher.finish())
    }
}

/// A hash of a token, to tell one from another without keeping it.
pub fn fingerprint(token: &Secret) -> u64 {
    let mut hasher = DefaultHasher::new();
    token.expose().hash(&mut hasher);
    hasher.finish()
}

fn unreadable(why: &str) -> HassError {
    HassError::Token(format!("hass.token_file {why}"))
}

fn read_file(path: &std::path::Path, warned: &AtomicBool) -> Result<Secret, HassError> {
    let file = std::fs::File::open(path).map_err(|e| unreadable(&format!("cannot be read ({})", e.kind())))?;
    let meta = file.metadata().map_err(|e| unreadable(&format!("cannot be read ({})", e.kind())))?;
    if !meta.is_file() {
        return Err(unreadable("is not a plain file"));
    }
    warn_if_shared(&meta, warned);
    let mut bytes = Vec::new();
    file.take(MAX_TOKEN_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| unreadable(&format!("cannot be read ({})", e.kind())))?;
    if bytes.len() > MAX_TOKEN_FILE_BYTES {
        return Err(unreadable(&format!("is larger than {MAX_TOKEN_FILE_BYTES} bytes")));
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| unreadable("is not UTF-8 text"))?.trim();
    if text.is_empty() || text.chars().any(char::is_control) {
        return Err(unreadable("holds no token"));
    }
    Ok(Secret::new(text))
}

/// On Unix a token file that group or others can read is said once: the
/// operator decides, the server does not refuse (a Docker secret is `0444`).
#[cfg(unix)]
fn warn_if_shared(meta: &std::fs::Metadata, warned: &AtomicBool) {
    use std::os::unix::fs::PermissionsExt;
    if meta.permissions().mode() & 0o044 != 0 && !warned.swap(true, Ordering::Relaxed) {
        tracing::warn!("hass.token_file can be read by other users of this machine: restrict it to this server's user");
    }
}

#[cfg(not(unix))]
fn warn_if_shared(_meta: &std::fs::Metadata, _warned: &AtomicBool) {
    let _ = Ordering::Relaxed;
}

#[cfg(test)]
#[path = "token_tests.rs"]
mod tests;
