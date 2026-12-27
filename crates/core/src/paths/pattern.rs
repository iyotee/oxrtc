//! Patterns: a path configuration's key that starts with `~` is a regular
//! expression, decision D(B) of the paths programme.
//!
//! Rust's `regex` is RE2-class like the Go `regexp` MediaMTX uses: linear in
//! the name, no backtracking, no look-around, no back-references, the same
//! leftmost-first matching and numbering of groups. It is configured so that a
//! pattern one of the two refuses the other mostly refuses too (the corpus
//! `tests/data/pattern_corpus.tsv`, made by `scripts/paths_corpus.py` on
//! MediaMTX 1.21.3's own `--validate-conf`, settles each case and the test
//! lists the few that stay different):
//!
//! * at most 1024 bytes, at most 32 groups;
//! * compiled at most 1 MiB, nested at most 250 deep;
//! * Go's own rules, written in [`super::golang`]: `\d \w \s \b` are ASCII,
//!   `\Q..\E` and a stray `{` are literals, a named group is a plain group,
//!   the flags are `i m s U`, a count above 1000 is refused, repetitions that
//!   multiply above 1000 are refused, `a**` is refused.
//!
//! Matching is unanchored like Go's `FindStringSubmatch` (`~cam` matches
//! `xcamx`): an operator writes `~^cam(\d+)$`.

use std::cmp::Ordering;

use regex::{Regex, RegexBuilder};

/// Longest pattern, in bytes, without its `~`.
pub const MAX_PATTERN_BYTES: usize = 1024;
/// Most capturing groups of a pattern.
pub const MAX_GROUPS: usize = 32;
/// Most memory a compiled pattern takes.
pub const SIZE_LIMIT: usize = 1 << 20;
/// Deepest nesting of a pattern.
pub const NEST_LIMIT: u32 = 250;
/// Go's repetition limit.
pub const REPEAT_LIMIT: u32 = 1000;

/// Why a pattern was refused. The text never holds the pattern.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PatternError {
    /// A key that does not start with `~`.
    #[error("a pattern starts with `~`")]
    NotAPattern,
    /// Longer than 1024 bytes.
    #[error("a regular expression of more than {MAX_PATTERN_BYTES} bytes")]
    TooLong,
    /// Not a regular expression of the dialect.
    #[error("invalid regular expression")]
    Invalid,
    /// Valid, but compiled it takes more than 1 MiB.
    #[error("a regular expression of more than 1 MiB compiled")]
    TooBig,
    /// More than 32 capturing groups.
    #[error("a regular expression of more than {MAX_GROUPS} groups")]
    TooManyGroups,
    /// A repetition count over 1000, or repetitions that multiply over 1000.
    #[error("a repetition over {REPEAT_LIMIT}")]
    Repeat,
    /// `a**`: a repetition of a repetition with no group between.
    #[error("invalid nested repetition operator")]
    NestedRepeat,
}

/// A compiled pattern of a path key.
#[derive(Debug, Clone)]
pub struct PathPattern {
    /// The expression as written, without its `~`.
    source: String,
    /// Go's reading of it, compiled by the `regex` crate ([`super::golang`]).
    regex: Regex,
    groups: usize,
}

impl PathPattern {
    /// Compiles a key written `~expression`.
    pub fn parse(key: &str) -> Result<Self, PatternError> {
        let text = key.strip_prefix('~').ok_or(PatternError::NotAPattern)?;
        Self::compile(text)
    }

    /// Compiles `expression` (no leading `~`).
    pub fn compile(text: &str) -> Result<Self, PatternError> {
        if text.len() > MAX_PATTERN_BYTES {
            return Err(PatternError::TooLong);
        }
        let translated = super::golang::translate(text)?;
        let regex =
            RegexBuilder::new(&translated).size_limit(SIZE_LIMIT).nest_limit(NEST_LIMIT).octal(true).build().map_err(
                |error| match error {
                    regex::Error::CompiledTooBig(_) => PatternError::TooBig,
                    _ => PatternError::Invalid,
                },
            )?;
        let groups = regex.captures_len() - 1;
        if groups > MAX_GROUPS {
            return Err(PatternError::TooManyGroups);
        }
        Ok(Self { source: text.to_owned(), regex, groups })
    }

    /// The expression as written, without its `~`.
    pub fn as_str(&self) -> &str {
        &self.source
    }

    /// Number of capturing groups.
    pub fn groups(&self) -> usize {
        self.groups
    }

    /// Whether the pattern matches anywhere in `name`.
    pub fn is_match(&self, name: &str) -> bool {
        self.regex.is_match(name)
    }

    /// What `FindStringSubmatch` gives for `name`: the groups `1..`, a group
    /// that took no part empty; `None` when the pattern does not match.
    pub fn captures(&self, name: &str) -> Option<Vec<String>> {
        let found = self.regex.captures(name)?;
        Some((1..=self.groups).map(|n| found.get(n).map_or_else(String::new, |m| m.as_str().to_owned())).collect())
    }
}

impl PartialEq for PathPattern {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Eq for PathPattern {}

/// A key of a `paths` table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathKey {
    /// A plain name.
    Exact(String),
    /// `~expression`.
    Pattern(PathPattern),
    /// `all`, `all_others` and `~^.*$`: every name no other key took (one of
    /// the three is allowed in a table).
    AllOthers,
}

impl PathKey {
    /// Reads a key: `all`, `all_others` and `~^.*$` are one alias; a key
    /// starting with `~` is a pattern; anything else is a name (checked by the
    /// caller as a [`super::StreamName`]).
    pub fn parse(key: &str) -> Result<Self, PatternError> {
        match key {
            "all" | "all_others" | "~^.*$" => Ok(Self::AllOthers),
            _ if key.starts_with('~') => PathPattern::parse(key).map(Self::Pattern),
            _ => Ok(Self::Exact(key.to_owned())),
        }
    }

    /// The text of the key as it is written in a file.
    pub fn text(&self) -> String {
        match self {
            Self::Exact(name) => name.clone(),
            Self::Pattern(pattern) => format!("~{}", pattern.as_str()),
            Self::AllOthers => "all_others".to_owned(),
        }
    }

    /// The order in which a table tries its keys after the exact names:
    /// patterns by the byte order of their text, the alias last
    /// (`conf/path.go` `FindPathConf`).
    pub fn order(&self, other: &Self) -> Ordering {
        let rank = |key: &Self| matches!(key, Self::AllOthers);
        rank(self).cmp(&rank(other)).then_with(|| self.text().cmp(&other.text()))
    }
}

#[cfg(test)]
#[path = "pattern_tests.rs"]
mod tests;
