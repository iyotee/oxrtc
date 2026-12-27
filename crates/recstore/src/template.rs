//! `record.path`: MediaMTX's `recordPath`, read into the directory no variable
//! changes (the root) and the parts of a path below it.
//!
//! | Variable | Written as |
//! |---|---|
//! | `%path` | the stream's name ([`crate::name`]) |
//! | `%Y %m %d %H %M %S` | the wall time of the segment's first sample, local: 4, 2, 2, 2, 2, 2 digits |
//! | `%f` | its microseconds, 6 digits |
//! | `%z` | the zone's offset from UTC then: `Z`, or `+HHMM`, `-HHMM` |
//! | `%s` | seconds since 1970, 10 digits |
//!
//! The rules are MediaMTX 1.21.3's: `%path`, and `%s` or all of `%Y %m %d %H
//! %M %S`; `%f` where recordings are played back; `%z` or `%s` or a warning,
//! because a local time alone names two instants in the hour a clock is set
//! back. A `%` that starts no variable is itself.
//!
//! Below the root, no part may be `.` or `..`, and one part holds one `%path`
//! at most, so that a file's name is read back one way only.

use std::path::{Path, PathBuf};

use crate::name::Platform;
use crate::walk::MAX_DEPTH;

/// Longest template.
pub const MAX_TEMPLATE_BYTES: usize = 512;

/// Most variables in one template (MediaMTX's default holds nine).
pub const MAX_VARIABLES: usize = 16;

/// What the segments of a recording are, which names their extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Container {
    /// Fragmented MP4 (`.mp4`).
    Fmp4,
    /// MPEG transport stream (`.ts`).
    MpegTs,
}

impl Container {
    /// The extension, with its dot.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Fmp4 => ".mp4",
            Self::MpegTs => ".ts",
        }
    }
}

/// Why a template, or a path made of it, is refused. It names the key and
/// never the value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TemplateError {
    /// Empty, or over [`MAX_TEMPLATE_BYTES`].
    #[error("record.path must be 1 to {MAX_TEMPLATE_BYTES} bytes")]
    Length,
    /// Over [`MAX_VARIABLES`].
    #[error("record.path holds more than {MAX_VARIABLES} variables")]
    Variables,
    /// No `%path`.
    #[error("record.path must hold %path")]
    NoStream,
    /// Neither `%s` nor a whole date and time.
    #[error("record.path must hold %s, or all of %Y %m %d %H %M %S")]
    NoTime,
    /// No `%f` where recordings are played back.
    #[error("record.path must hold %f when playback is on")]
    NoMicros,
    /// Ends in a separator.
    #[error("record.path must end in a file name")]
    NoFile,
    /// More parts below the root than a walk looks into.
    #[error("record.path may hold {MAX_DEPTH} parts at most after its root")]
    Depth,
    /// `.` or `..` after the first variable.
    #[error("record.path may not hold \".\" or \"..\" after its first variable")]
    Dots,
    /// Two `%path` in one directory or file name.
    #[error("record.path may hold %path once in one directory or file name")]
    TwoNames,
    /// A character no file of this system holds.
    #[error("record.path holds a character a file name here cannot hold")]
    Character,
    /// The root could not be made absolute.
    #[error("record.path names a directory that cannot be resolved")]
    Root,
    /// Not a stream name.
    #[error("record.path: not a stream name")]
    Name,
    /// A wall time before 1970 or after the year 9999: a clock that was never
    /// set.
    #[error("record.path: the clock is before 1970 or past the year 9999")]
    Clock,
    /// A part of the path made of it would be a device, be read as another
    /// directory, or be over 255 bytes.
    #[error("record.path makes a file or directory name this system cannot hold")]
    Component,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Var {
    Stream,
    Year,
    Month,
    Day,
    Hour,
    Minute,
    Second,
    Micros,
    Zone,
    Unix,
}

/// The variables as they are written; none is the start of another.
const VARIABLES: [(&str, Var); 10] = [
    ("%path", Var::Stream),
    ("%Y", Var::Year),
    ("%m", Var::Month),
    ("%d", Var::Day),
    ("%H", Var::Hour),
    ("%M", Var::Minute),
    ("%S", Var::Second),
    ("%f", Var::Micros),
    ("%z", Var::Zone),
    ("%s", Var::Unix),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Token {
    Text(String),
    Var(Var),
}

/// A checked template of segment paths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathTemplate {
    /// The directory no variable changes, absolute.
    pub(crate) root: PathBuf,
    /// Each part of a path below the root; the last one is the file's name,
    /// extension included.
    pub(crate) parts: Vec<Vec<Token>>,
    pub(crate) platform: Platform,
}

impl PathTemplate {
    /// Reads `text` for the segments of `container` on this system. A relative
    /// root is taken from the working directory, as MediaMTX takes it.
    pub fn parse(text: &str, container: Container) -> Result<Self, TemplateError> {
        Self::parse_for(text, container, Platform::HOST)
    }

    /// As [`Self::parse`], for the file names of `platform`.
    pub fn parse_for(text: &str, container: Container, platform: Platform) -> Result<Self, TemplateError> {
        if text.is_empty() || text.len() > MAX_TEMPLATE_BYTES {
            return Err(TemplateError::Length);
        }
        if text.chars().any(char::is_control) {
            return Err(TemplateError::Character);
        }
        // What this build's system takes for a separator is one whatever the
        // platform asked for: no part may then hold another directory.
        let separator = |c: char| c == '/' || (c == '\\' && (platform == Platform::Windows || cfg!(windows)));
        let first = text.char_indices().find(|&(at, _)| variable_at(text, at).is_some()).map(|(at, _)| at);
        let head = text.get(..first.ok_or(TemplateError::NoStream)?).unwrap_or_default();
        // The root keeps its last separator: `/` and `C:/` are roots.
        let cut = head.rfind(separator).map_or(0, |at| at + 1);
        let (root, below) = text.split_at_checked(cut).ok_or(TemplateError::Root)?;
        let root = if root.is_empty() { "." } else { root };
        let root = std::path::absolute(Path::new(root)).map_err(|_| TemplateError::Root)?;
        // A root that is no directory (`//` on Windows, the start of a share's
        // name and nothing more) would not hold what is put under it. One
        // part pushed onto it is not enough to see that: Windows reads
        // `\\x` as root alone, same as `\\`, and only turns a share's name
        // into its own prefix once a *second* part follows it (`\\x\y`), so
        // what is below that root is no longer where `root` said it was.
        // Two parts, pushed as a template's segments are, is what a template
        // of one part or more below the root must still hold under it.
        let probe = root.join("record-probe-a").join("record-probe-b");
        let under = Path::new("record-probe-a").join("record-probe-b");
        if probe.strip_prefix(&root).ok() != Some(under.as_path()) {
            return Err(TemplateError::Root);
        }
        if below.ends_with(separator) {
            return Err(TemplateError::NoFile);
        }

        let mut parts = Vec::new();
        for part in below.split(separator).filter(|part| !part.is_empty()) {
            if matches!(part, "." | "..") {
                return Err(TemplateError::Dots);
            }
            let tokens = tokens(part, platform)?;
            if tokens.iter().filter(|t| **t == Token::Var(Var::Stream)).count() > 1 {
                return Err(TemplateError::TwoNames);
            }
            parts.push(tokens);
        }
        if parts.len() > MAX_DEPTH {
            return Err(TemplateError::Depth);
        }
        parts.last_mut().ok_or(TemplateError::NoFile)?.push(Token::Text(container.extension().to_owned()));
        let template = Self { root, parts, platform };

        let variables = template.parts.iter().flatten().filter(|t| matches!(t, Token::Var(_))).count();
        if variables > MAX_VARIABLES {
            return Err(TemplateError::Variables);
        }
        if !template.holds(Var::Stream) {
            return Err(TemplateError::NoStream);
        }
        let date = [Var::Year, Var::Month, Var::Day, Var::Hour, Var::Minute, Var::Second];
        if !template.holds(Var::Unix) && !date.iter().all(|&var| template.holds(var)) {
            return Err(TemplateError::NoTime);
        }
        Ok(template)
    }

    pub(crate) fn holds(&self, var: Var) -> bool {
        self.parts.iter().flatten().any(|t| *t == Token::Var(var))
    }

    /// Refuses a template playback cannot list: two segments of one second
    /// would be one name.
    pub fn check_playback(&self) -> Result<(), TemplateError> {
        if self.holds(Var::Micros) { Ok(()) } else { Err(TemplateError::NoMicros) }
    }

    /// What to warn of when recording with this template, if anything.
    pub fn warning(&self) -> Option<&'static str> {
        (!self.holds(Var::Zone) && !self.holds(Var::Unix)).then_some(
            "record.path without %z or %s names two times alike when the clock is set back: \
             segments are then overwritten or listed at the wrong time",
        )
    }

    /// The finest difference between two start times this template names
    /// differently: a microsecond with `%f`, else a second. A recorder that
    /// finds its segment's name taken moves its start by this much.
    pub fn resolution(&self) -> std::time::Duration {
        if self.holds(Var::Micros) { std::time::Duration::from_micros(1) } else { std::time::Duration::from_secs(1) }
    }

    /// The directory every segment is under, absolute.
    pub fn root(&self) -> &Path {
        &self.root
    }
}

/// The variable written at byte `at` of `text`, and its length.
fn variable_at(text: &str, at: usize) -> Option<(Var, usize)> {
    let rest = text.get(at..)?;
    VARIABLES.iter().find(|(written, _)| rest.starts_with(written)).map(|&(written, var)| (var, written.len()))
}

/// One part of a path, cut into its variables and the text between them.
fn tokens(part: &str, platform: Platform) -> Result<Vec<Token>, TemplateError> {
    let mut tokens = Vec::new();
    let mut text = String::new();
    let mut at = 0;
    while let Some(c) = part.get(at..).and_then(|rest| rest.chars().next()) {
        if let Some((var, len)) = variable_at(part, at) {
            if !text.is_empty() {
                tokens.push(Token::Text(std::mem::take(&mut text)));
            }
            tokens.push(Token::Var(var));
            at += len;
        } else {
            if !platform.takes(c) || !Platform::HOST.takes(c) {
                return Err(TemplateError::Character);
            }
            text.push(c);
            at += c.len_utf8();
        }
    }
    if !text.is_empty() {
        tokens.push(Token::Text(text));
    }
    Ok(tokens)
}

#[cfg(test)]
#[path = "template_tests.rs"]
mod tests;
