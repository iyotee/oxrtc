//! Which streams record (`record.streams`): exact names, MediaMTX's
//! `~pattern` regular expressions and `*` for every stream.
//!
//! The order is MediaMTX 1.21.3's (`conf/path.go`, `FindPathConf`): an exact
//! name first; else the patterns, in the byte order of their text, the first
//! that matches anywhere in the name (unanchored: `~cam` matches `xcamx`);
//! `*` (MediaMTX's `all_others`) last. An entry may say that a stream is not
//! recorded, which is how `*` takes every stream but a few.

use std::collections::{BTreeMap, BTreeSet};

use regex::{Regex, RegexBuilder};
use thiserror::Error;

use crate::section::RecordOverrides;

/// Most entries in `record.streams`.
pub const MAX_ENTRIES: usize = 1024;
/// Most `~pattern` entries.
pub const MAX_PATTERNS: usize = 64;
/// Longest pattern, in bytes, without its `~`.
pub const MAX_PATTERN_BYTES: usize = 1024;
/// Most memory a compiled pattern takes.
const SIZE_LIMIT: usize = 1 << 20;
/// Deepest nesting of a pattern.
const NEST_LIMIT: u32 = 250;

/// Why an entry cannot be taken. The message names no value.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SelectError {
    /// Neither a stream name, a `~pattern` nor `*`.
    #[error("not a stream name (A-Z a-z 0-9 _ . -), a ~pattern or *")]
    Name,
    /// The pattern does not compile within its bounds.
    #[error("invalid regular expression, or one over 1 MiB compiled")]
    Pattern,
    /// The pattern is longer than [`MAX_PATTERN_BYTES`].
    #[error("a regular expression of more than {MAX_PATTERN_BYTES} bytes")]
    PatternTooLong,
    /// More than [`MAX_PATTERNS`] patterns or [`MAX_ENTRIES`] entries.
    #[error("too many entries ({MAX_ENTRIES} at most, {MAX_PATTERNS} of them patterns)")]
    TooMany,
    /// The same entry twice.
    #[error("an entry named twice")]
    Twice,
}

/// How a stream was selected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum By {
    /// By its own name.
    Name,
    /// By a `~pattern`.
    Pattern,
    /// By `*`.
    Any,
}

/// A compiled `~pattern`, equal to another when their text is.
#[derive(Debug, Clone)]
struct Pattern(Regex);

impl PartialEq for Pattern {
    fn eq(&self, other: &Self) -> bool {
        self.0.as_str() == other.0.as_str()
    }
}

impl Eq for Pattern {}

/// What an entry says of the streams it names: how to record them, or `None`
/// for not at all.
type Choice = Option<RecordOverrides>;

/// `record.streams`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Selector {
    names: BTreeMap<String, Choice>,
    /// In the byte order of their text.
    patterns: Vec<(Pattern, Choice)>,
    any: Option<Choice>,
}

impl Selector {
    /// Adds the entry `entry` (`cam`, `~^cam\d+$`, `*`): recorded with
    /// `choice`, or not recorded when it is `None`.
    pub fn insert(&mut self, entry: &str, choice: Option<RecordOverrides>) -> Result<(), SelectError> {
        if self.len() >= MAX_ENTRIES {
            return Err(SelectError::TooMany);
        }
        if entry == "*" {
            if self.any.is_some() {
                return Err(SelectError::Twice);
            }
            self.any = Some(choice);
        } else if let Some(text) = entry.strip_prefix('~') {
            let pattern = compile(text)?;
            let at = match self.patterns.binary_search_by(|(held, _)| held.0.as_str().cmp(text)) {
                Ok(_) => return Err(SelectError::Twice),
                Err(at) => at,
            };
            if self.patterns.len() >= MAX_PATTERNS {
                return Err(SelectError::TooMany);
            }
            self.patterns.insert(at, (pattern, choice));
        } else {
            if !oxrtc_core::paths::is_plain_name(entry) {
                return Err(SelectError::Name);
            }
            if self.names.insert(entry.to_owned(), choice).is_some() {
                return Err(SelectError::Twice);
            }
        }
        Ok(())
    }

    /// The entry that speaks for stream `name`, if one records it: how it was
    /// found, and what its entry changes.
    pub fn pick(&self, name: &str) -> Option<(By, &RecordOverrides)> {
        let (by, choice) = if let Some(choice) = self.names.get(name) {
            (By::Name, choice)
        } else if let Some((_, choice)) = self.patterns.iter().find(|(pattern, _)| pattern.0.is_match(name)) {
            (By::Pattern, choice)
        } else {
            (By::Any, self.any.as_ref()?)
        };
        choice.as_ref().map(|overrides| (by, overrides))
    }

    /// Every entry's overrides, for the checks that tie two keys together.
    pub fn overrides(&self) -> impl Iterator<Item = &RecordOverrides> {
        let patterns = self.patterns.iter().map(|(_, choice)| choice);
        self.names.values().chain(patterns).chain(self.any.iter()).flatten()
    }

    /// The exact names that are recorded: what a recorder is expected for
    /// even before the stream exists.
    pub fn named(&self) -> BTreeSet<&str> {
        self.names.iter().filter(|(_, choice)| choice.is_some()).map(|(name, _)| name.as_str()).collect()
    }

    /// Number of entries.
    pub fn len(&self) -> usize {
        self.names.len() + self.patterns.len() + usize::from(self.any.is_some())
    }

    /// Whether there is no entry: nothing is recorded.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

fn compile(text: &str) -> Result<Pattern, SelectError> {
    if text.len() > MAX_PATTERN_BYTES {
        return Err(SelectError::PatternTooLong);
    }
    RegexBuilder::new(text)
        .size_limit(SIZE_LIMIT)
        .nest_limit(NEST_LIMIT)
        .build()
        .map(Pattern)
        .map_err(|_| SelectError::Pattern)
}

#[cfg(test)]
#[path = "select_tests.rs"]
mod tests;
