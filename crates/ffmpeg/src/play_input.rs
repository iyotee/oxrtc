//! What a request may ask the server to play (`/api/ffmpeg`, `/api/streams?dst=&src=`):
//! one input, classified and checked before any FFmpeg starts, and handed to
//! FFmpeg as the one argument it is (D65).
//!
//! A [`PlayInput`] can only be made by [`PlayInput::classify`], so the player
//! is never handed a string nobody looked at:
//!
//! - a URL of a scheme the policy takes (`http`, `https`, `rtsp`, `rtsps`), its
//!   host well formed and, where the policy says so, not a private one;
//! - or a local file, only inside `talk.media_dirs` (canonicalised, so that a
//!   link or a `..` that leaves the directory is refused), a regular file, and
//!   handed to FFmpeg by its canonical absolute path: a name that looks like an
//!   option (`-i`), a protocol (`concat:`, `pipe:0`, `lavfi`'s `-f`) or a
//!   pattern never reaches FFmpeg as it was written.
//!
//! Every other protocol (`file:`, `concat:`, `pipe:`, `data:`, `subfile:`, `udp:`,
//! `tcp:`...) is refused by name, and the protocol whitelist of the command
//! line (`play_args.rs`) is the second wall behind that one.

use std::fmt;
use std::path::{Path, PathBuf};

use thiserror::Error;

use crate::play_url::{host_of, is_private_host};

/// The longest input accepted, in bytes: a URL or a path.
pub const MAX_INPUT_BYTES: usize = 4096;

/// What a request may read: `talk.media_dirs`, `talk.allow_urls`,
/// `talk.allow_private_urls` and `talk.go2rtc_input_policy` of the configuration.
#[derive(Debug, Clone)]
pub struct InputPolicy {
    /// The directories local files may be read from; none (the default) refuses
    /// every local path.
    pub media_dirs: Vec<PathBuf>,
    /// Whether an `http`, `https`, `rtsp` or `rtsps` URL may be read.
    pub allow_urls: bool,
    /// Whether a URL may name a private, loopback or link-local address (Home
    /// Assistant's text-to-speech proxy and a NAS are private addresses).
    pub allow_private_urls: bool,
    /// go2rtc's rule: any local path that exists is read. Unsafe; off.
    pub any_path: bool,
}

impl Default for InputPolicy {
    fn default() -> Self {
        Self { media_dirs: Vec::new(), allow_urls: true, allow_private_urls: true, any_path: false }
    }
}

/// How an input is paced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Pacing {
    /// A file (local, or over HTTP) is read at its own rate (`-re`); a
    /// `rtsp:` input is live. go2rtc's `#input=file` is [`Realtime`](Self::Realtime)
    /// and a bare `ffmpeg:<url>` is `Live`.
    #[default]
    Auto,
    /// Read at the rate of the sound (`-re`): a file.
    Realtime,
    /// Read as it comes (no `-re`, low-delay flags for HTTP): another stream.
    Live,
}

/// Why an input is refused. The text is for the caller of the request.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum InputError {
    /// Nothing, or only blanks.
    #[error("no input")]
    Empty,
    /// Longer than [`MAX_INPUT_BYTES`].
    #[error("the input is {0} bytes long, the limit is {MAX_INPUT_BYTES}")]
    TooLong(usize),
    /// A control character (a newline, a NUL, an escape).
    #[error("the input holds a control character")]
    Control,
    /// A scheme this server does not play.
    #[error("{0}: is not a protocol a request may play (http, https, rtsp, rtsps or a file of talk.media_dirs)")]
    Scheme(String),
    /// `talk.allow_urls` is off.
    #[error("playing a URL is off (talk.allow_urls)")]
    UrlsOff,
    /// Not a URL this server reads: its reason.
    #[error("not a valid URL: {0}")]
    BadUrl(&'static str),
    /// A private address while `talk.allow_private_urls` is off.
    #[error("{0}: a private address, refused (talk.allow_private_urls)")]
    PrivateUrl(String),
    /// A local path with no directory to read from.
    #[error("playing a local file is off (talk.media_dirs names no directory)")]
    FilesOff,
    /// A local path that is not where the policy reads.
    #[error("not a file of talk.media_dirs")]
    OutsideMediaDirs,
    /// No such file.
    #[error("no such file")]
    NotFound,
    /// A directory, a device, a pipe.
    #[error("not a regular file")]
    NotAFile,
}

#[derive(Clone, PartialEq, Eq)]
enum Source {
    File(PathBuf),
    Url,
}

/// One input to play, checked: FFmpeg's one `-i` argument and how it is paced.
#[derive(Clone, PartialEq, Eq)]
pub struct PlayInput {
    source: Source,
    argument: String,
    realtime: bool,
}

impl fmt::Display for PlayInput {
    /// The input as the log may say it: the user information and the secret
    /// query values of a URL are hidden, a file is named by its path.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&oxrtc_core::spec::redact(&self.argument))
    }
}

impl fmt::Debug for PlayInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlayInput").field("input", &self.to_string()).field("realtime", &self.realtime).finish()
    }
}

/// The scheme of `text` as FFmpeg reads one: letters, digits, `+`, `-` and `.`
/// before a colon, at least two of them (a single letter is a drive).
fn scheme_of(text: &str) -> Option<&str> {
    let (scheme, _) = text.split_once(':')?;
    let valid = scheme.len() >= 2
        && scheme.bytes().next().is_some_and(|b| b.is_ascii_alphabetic())
        && scheme.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'));
    valid.then_some(scheme)
}

impl PlayInput {
    /// Checks `text` against `policy`.
    ///
    /// A local path reaches the file system (`canonicalize`): call it from a
    /// thread that may block.
    ///
    /// # Errors
    ///
    /// Why the input is refused; nothing has been started.
    pub fn classify(text: &str, pacing: Pacing, policy: &InputPolicy) -> Result<Self, InputError> {
        if text.len() > MAX_INPUT_BYTES {
            return Err(InputError::TooLong(text.len()));
        }
        if text.chars().any(char::is_control) {
            return Err(InputError::Control);
        }
        if text.trim().is_empty() {
            return Err(InputError::Empty);
        }
        match scheme_of(text) {
            Some(scheme) => Self::url(text, scheme, pacing, policy),
            None => Self::file(text, policy),
        }
    }

    fn url(text: &str, scheme: &str, pacing: Pacing, policy: &InputPolicy) -> Result<Self, InputError> {
        let scheme = scheme.to_ascii_lowercase();
        if !matches!(scheme.as_str(), "http" | "https" | "rtsp" | "rtsps") {
            return Err(InputError::Scheme(scheme));
        }
        if !policy.allow_urls {
            return Err(InputError::UrlsOff);
        }
        let rest = text.get(scheme.len()..).and_then(|r| r.strip_prefix("://")).ok_or(InputError::BadUrl("no //"))?;
        if rest.chars().any(|c| c.is_whitespace() || matches!(c, '\\' | '"' | '<' | '>')) {
            return Err(InputError::BadUrl("a space, a backslash or a quote: write it percent-encoded"));
        }
        // FFmpeg's `av_url_split` ends the authority at `/` or `?` and not at `#`:
        // `http://example.com#@127.0.0.1/` reaches 127.0.0.1 there.
        let authority_end = rest.find(['/', '?']).unwrap_or(rest.len());
        let authority = rest.get(..authority_end).unwrap_or_default();
        let host = host_of(authority).map_err(InputError::BadUrl)?;
        if !policy.allow_private_urls && is_private_host(host) {
            return Err(InputError::PrivateUrl(host.to_owned()));
        }
        let live = match pacing {
            Pacing::Auto => scheme.starts_with("rtsp"),
            Pacing::Realtime => false,
            Pacing::Live => true,
        };
        // The scheme is written in lower case; the rest as it came.
        Ok(Self { source: Source::Url, argument: format!("{scheme}://{rest}"), realtime: !live })
    }

    fn file(text: &str, policy: &InputPolicy) -> Result<Self, InputError> {
        if !policy.any_path && policy.media_dirs.is_empty() {
            return Err(InputError::FilesOff);
        }
        let path = resolve(text, policy)?;
        let metadata = std::fs::metadata(&path).map_err(|_| InputError::NotFound)?;
        if !metadata.is_file() {
            return Err(InputError::NotAFile);
        }
        let argument = path.to_str().ok_or(InputError::BadUrl("a path that is not text"))?.to_owned();
        // A file is always read at its own rate: never at the speed of the disk.
        Ok(Self { source: Source::File(path), argument, realtime: true })
    }

    /// The one argument FFmpeg is given after `-i`: a URL, or a canonical
    /// absolute path. Never starts with `-`.
    #[must_use]
    pub fn argument(&self) -> &str {
        &self.argument
    }

    /// The canonical path of a local file.
    #[must_use]
    pub fn path(&self) -> Option<&Path> {
        match &self.source {
            Source::File(path) => Some(path),
            Source::Url => None,
        }
    }

    /// Whether it is a local file.
    #[must_use]
    pub fn is_file(&self) -> bool {
        matches!(self.source, Source::File(_))
    }

    /// Whether it is read at the rate of its sound (`-re`) rather than as it comes.
    #[must_use]
    pub fn realtime(&self) -> bool {
        self.realtime
    }

    /// Whether it is an `rtsp:` or `rtsps:` URL.
    #[must_use]
    pub fn is_rtsp(&self) -> bool {
        self.argument.starts_with("rtsp")
    }
}

/// The canonical path `text` names, inside the policy.
fn resolve(text: &str, policy: &InputPolicy) -> Result<PathBuf, InputError> {
    let given = Path::new(text);
    if policy.any_path {
        return std::fs::canonicalize(given).map(plain).map_err(|_| InputError::NotFound);
    }
    let dirs: Vec<PathBuf> =
        policy.media_dirs.iter().filter_map(|dir| std::fs::canonicalize(dir).ok().map(plain)).collect();
    let candidates: Vec<PathBuf> =
        if given.is_absolute() { vec![given.to_owned()] } else { dirs.iter().map(|dir| dir.join(given)).collect() };
    let mut found = None;
    for candidate in candidates {
        if let Ok(real) = std::fs::canonicalize(&candidate).map(plain) {
            found = Some(real);
            break;
        }
    }
    let real =
        found.ok_or(if dirs.is_empty() { InputError::OutsideMediaDirs } else { InputError::NotFound })?;
    if dirs.iter().any(|dir| real.starts_with(dir)) { Ok(real) } else { Err(InputError::OutsideMediaDirs) }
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
#[path = "play_input_tests.rs"]
mod tests;
