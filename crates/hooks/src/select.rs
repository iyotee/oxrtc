//! Which streams and which events a rule names (`docs/HOOKS.md`, "Selecting").
//!
//! One pattern type for streams, the one the paths programme shares: an exact
//! name, `*` for any, a glob with `*` and `?`, or `~expression`, a regular
//! expression matched anywhere in the name as MediaMTX matches its path keys
//! (the groups are `G1`..`G9` of a template). The expression is compiled once,
//! at load, by [`oxrtc_core::paths::PathPattern`] (linear time, no
//! backtracking, 1 MiB compiled at most), under the tighter bounds of a rule:
//! 256 bytes, 64 entries to a selector.
//!
//! Events are named by their catalogue name or a glob over it (`reader.*`,
//! `record.segment.completed`, `*`); a name that can match no event is refused
//! when the file is read, which is how a typo is found.

use oxrtc_core::paths::{PathPattern, validate_stream_name};
use thiserror::Error;

use crate::kind::{EventKind, valid_external_name};

/// Longest `~expression` of a rule, in bytes, without its `~`.
pub const MAX_PATTERN_BYTES: usize = 256;
/// Most entries in one selector.
pub const MAX_ENTRIES: usize = 64;
/// Longest glob, in bytes.
pub const MAX_GLOB_BYTES: usize = 256;

/// Why an entry was refused. The text never holds the entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum SelectError {
    /// No entry text.
    #[error("an entry is not empty")]
    Empty,
    /// More than [`MAX_ENTRIES`].
    #[error("at most {MAX_ENTRIES} entries")]
    TooMany,
    /// A `~expression` of more than [`MAX_PATTERN_BYTES`].
    #[error("a regular expression of more than {MAX_PATTERN_BYTES} bytes")]
    PatternTooLong,
    /// A `~expression` the engine refuses (invalid, too big, too many groups).
    #[error("a regular expression the engine refuses")]
    Pattern,
    /// A glob of more than [`MAX_GLOB_BYTES`].
    #[error("a pattern of more than {MAX_GLOB_BYTES} bytes")]
    GlobTooLong,
    /// Not a name a stream can have.
    #[error("not a stream name")]
    Name,
    /// An event entry no event of the catalogue can match.
    #[error("matches no event of the catalogue (docs/HOOKS.md lists the names)")]
    NoEvent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Entry {
    Any,
    Exact(String),
    Glob(String),
    Regex(PathPattern),
}

/// `*` and `?` in a glob; the rest is literal. Iterative, so a hostile
/// pattern cannot recurse: the cost is at most `pattern.len() * name.len()`.
#[must_use]
pub fn glob_matches(pattern: &str, name: &str) -> bool {
    let (pattern, name) = (pattern.as_bytes(), name.as_bytes());
    let (mut p, mut n) = (0, 0);
    let mut resume: Option<(usize, usize)> = None;
    while n < name.len() {
        match pattern.get(p) {
            Some(b'*') => {
                resume = Some((p + 1, n));
                p += 1;
            }
            Some(b'?') => {
                p += 1;
                n += 1;
            }
            Some(&c) if name.get(n) == Some(&c) => {
                p += 1;
                n += 1;
            }
            _ => match resume {
                Some((rp, rn)) => {
                    p = rp;
                    n = rn + 1;
                    resume = Some((rp, rn + 1));
                }
                None => return false,
            },
        }
    }
    pattern.get(p..).is_some_and(|rest| rest.iter().all(|&c| c == b'*'))
}

/// The groups a regular-expression entry captured (`G1`, `G2`...); empty for
/// every other kind of entry.
pub type Groups = Vec<String>;

/// The streams a rule names. An empty selector names every stream.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StreamSelector {
    entries: Vec<Entry>,
}

impl StreamSelector {
    /// The selector that names every stream.
    #[must_use]
    pub fn any() -> Self {
        Self::default()
    }

    /// Reads the entries of a rule's `streams:` list.
    ///
    /// # Errors
    /// The first entry that is not an exact name, `*`, a glob or a `~expression`.
    pub fn parse<S: AsRef<str>>(entries: &[S]) -> Result<Self, SelectError> {
        if entries.len() > MAX_ENTRIES {
            return Err(SelectError::TooMany);
        }
        entries
            .iter()
            .map(|entry| Self::entry(entry.as_ref()))
            .collect::<Result<_, _>>()
            .map(|entries| Self { entries })
    }

    fn entry(text: &str) -> Result<Entry, SelectError> {
        if text.is_empty() {
            return Err(SelectError::Empty);
        }
        if let Some(expression) = text.strip_prefix('~') {
            if expression.len() > MAX_PATTERN_BYTES {
                return Err(SelectError::PatternTooLong);
            }
            return PathPattern::compile(expression).map(Entry::Regex).map_err(|_| SelectError::Pattern);
        }
        if text == "*" {
            return Ok(Entry::Any);
        }
        if text.len() > MAX_GLOB_BYTES {
            return Err(SelectError::GlobTooLong);
        }
        let globbed = text.contains(['*', '?']);
        let plain = text.replace(['*', '?'], "x");
        if validate_stream_name(&plain).is_err() {
            return Err(SelectError::Name);
        }
        Ok(if globbed { Entry::Glob(text.to_owned()) } else { Entry::Exact(text.to_owned()) })
    }

    /// Whether the selector names every stream.
    #[must_use]
    pub fn is_any(&self) -> bool {
        self.entries.is_empty() || self.entries.contains(&Entry::Any)
    }

    /// Number of entries (0 for every stream).
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether there is no entry (every stream is named).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// How many of the entries are regular expressions.
    #[must_use]
    pub fn regex_count(&self) -> usize {
        self.entries.iter().filter(|entry| matches!(entry, Entry::Regex(_))).count()
    }

    /// Whether a stream is named; if it is, the groups of the first entry that
    /// names it (empty unless that entry is a `~expression`). A name is matched
    /// at most once per entry.
    #[must_use]
    pub fn select(&self, stream: &str) -> Option<Groups> {
        if self.entries.is_empty() {
            return Some(Groups::new());
        }
        self.entries.iter().find_map(|entry| match entry {
            Entry::Any => Some(Groups::new()),
            Entry::Exact(name) => (name == stream).then(Groups::new),
            Entry::Glob(pattern) => glob_matches(pattern, stream).then(Groups::new),
            Entry::Regex(pattern) => pattern.captures(stream),
        })
    }

    /// Whether a stream is named.
    #[must_use]
    pub fn matches(&self, stream: &str) -> bool {
        self.select(stream).is_some()
    }
}

/// The events a rule names, by catalogue name or glob.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventSelector {
    /// `None`: the default set, every event but the two noisy ones.
    patterns: Option<Vec<String>>,
}

impl Default for EventSelector {
    fn default() -> Self {
        Self::default_set()
    }
}

/// The two events a default rule does not receive: they are periodic.
const NOISY: [EventKind; 2] = [EventKind::ServerKeepalive, EventKind::StreamUnwatched];

impl EventSelector {
    /// Every event except `server.keepalive` and `stream.unwatched`.
    #[must_use]
    pub fn default_set() -> Self {
        Self { patterns: None }
    }

    /// Reads a rule's `events:` list.
    ///
    /// # Errors
    /// An empty list or entry, more than [`MAX_ENTRIES`], or an entry that can
    /// match no event of the catalogue.
    pub fn parse<S: AsRef<str>>(entries: &[S]) -> Result<Self, SelectError> {
        if entries.is_empty() {
            return Err(SelectError::Empty);
        }
        if entries.len() > MAX_ENTRIES {
            return Err(SelectError::TooMany);
        }
        let mut patterns = Vec::with_capacity(entries.len());
        for entry in entries {
            let text = entry.as_ref();
            if text.is_empty() {
                return Err(SelectError::Empty);
            }
            if text.len() > MAX_GLOB_BYTES {
                return Err(SelectError::GlobTooLong);
            }
            if !can_match_an_event(text) {
                return Err(SelectError::NoEvent);
            }
            patterns.push(text.to_owned());
        }
        Ok(Self { patterns: Some(patterns) })
    }

    /// Whether an event of this wire name (`reader.started`, `external.door`)
    /// is received.
    #[must_use]
    pub fn matches_name(&self, wire: &str) -> bool {
        match &self.patterns {
            Some(patterns) => patterns.iter().any(|pattern| glob_matches(pattern, wire)),
            None => EventKind::parse(wire).is_ok_and(|(kind, _)| !NOISY.contains(&kind)),
        }
    }

    /// Whether the selector is the default set.
    #[must_use]
    pub fn is_default(&self) -> bool {
        self.patterns.is_none()
    }
}

/// Whether a glob can match at least one name an event can have: a catalogue
/// name, or `external.<name>` with a valid name.
fn can_match_an_event(pattern: &str) -> bool {
    if EventKind::ALL.iter().any(|kind| *kind != EventKind::External && glob_matches(pattern, kind.name())) {
        return true;
    }
    // `external.<name>` is open-ended: a glob that begins with `external.` is
    // judged by what its name part could be; any other glob (`*`, `ex*`) by
    // whether it accepts one name an external event can have.
    match pattern.strip_prefix("external.") {
        Some(rest) => valid_external_name(&rest.replace(['*', '?'], "x")),
        None => glob_matches(pattern, "external.x"),
    }
}

#[cfg(test)]
#[path = "select_tests.rs"]
mod tests;
