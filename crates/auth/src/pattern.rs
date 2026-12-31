//! What a permission's `path` can be: nothing (any stream), a stream name, a
//! `~regular expression`, a glob (`cam*`), and `except` lists of the same.
//!
//! MediaMTX knows the first three. The regular expression is read by the
//! dialect the paths programme already compiles (`oxrtc_core::paths`: Go's
//! `regexp`, which MediaMTX uses, on Rust's linear-time engine), and is
//! unanchored like MediaMTX's: `~cam` matches `xcamx`, an operator writes
//! `~^cam$`. The glob is oxrtc's: only `*`, which stands for any run of
//! characters, matched without recursion. Nothing here backtracks, so a
//! pattern written to take the CPU has nothing to take it with.

use oxrtc_core::paths::{PathPattern, PatternError as RegexError, validate_stream_name};

/// Longest pattern, in bytes.
pub const MAX_PATTERN_BYTES: usize = 256;
/// Most regular expressions compiled for the whole configuration.
pub const MAX_REGEXES: usize = 1024;

/// Why a pattern is refused. Never quotes the pattern.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PatternError {
    /// More than 256 bytes.
    #[error("a path pattern of more than {MAX_PATTERN_BYTES} bytes")]
    TooLong,
    /// A plain name that is not a stream name.
    #[error("not a valid stream name")]
    BadName,
    /// A glob with a character a stream name cannot hold.
    #[error("a glob with a character no stream name holds")]
    BadGlob,
    /// A `~` expression the dialect refuses.
    #[error("invalid regular expression: {0}")]
    Regex(RegexError),
    /// More than 1024 regular expressions in the configuration.
    #[error("more than {MAX_REGEXES} regular expressions in all")]
    TooManyRegexes,
}

/// How many regular expressions the configuration may still compile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegexBudget(usize);

impl RegexBudget {
    /// The whole configuration's budget: [`MAX_REGEXES`].
    pub const fn new() -> Self {
        Self(MAX_REGEXES)
    }

    /// Regular expressions compiled so far.
    pub fn used(&self) -> usize {
        MAX_REGEXES - self.0
    }
}

impl Default for RegexBudget {
    fn default() -> Self {
        Self::new()
    }
}

/// One pattern.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pattern {
    /// Every stream.
    Any,
    /// This name.
    Exact(String),
    /// A glob: the literal pieces between the stars, and whether the pattern
    /// starts and ends with one.
    Glob(Glob),
    /// `~expression`.
    Regex(PathPattern),
}

/// A pattern with `*` in it, kept as the literals between the stars.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Glob {
    pieces: Vec<String>,
    open_start: bool,
    open_end: bool,
}

impl Glob {
    fn parse(text: &str) -> Result<Self, PatternError> {
        let pieces: Vec<String> = text.split('*').filter(|piece| !piece.is_empty()).map(str::to_owned).collect();
        // A name's own rule, with the star standing in for one letter.
        if validate_stream_name(&text.replace('*', "a")).is_err() {
            return Err(PatternError::BadGlob);
        }
        Ok(Self { pieces, open_start: text.starts_with('*'), open_end: text.ends_with('*') })
    }

    /// Whether `name` fits: the first piece starts it (unless the pattern
    /// opens with a star), the last one ends it (unless it closes with one),
    /// the rest follow in order. A leftmost scan is enough for a pattern with
    /// no `?`: taking the earliest place for a piece never costs a later one.
    fn matches(&self, name: &str) -> bool {
        if self.pieces.is_empty() {
            // Only stars: any name.
            return true;
        }
        let mut at = 0usize;
        let last = self.pieces.len() - 1;
        for (index, piece) in self.pieces.iter().enumerate() {
            let tail = name.get(at..).unwrap_or_default();
            if index == 0 && !self.open_start {
                if !tail.starts_with(piece.as_str()) {
                    return false;
                }
                at += piece.len();
            } else if index == last && !self.open_end {
                // Anchored at the end, and past what earlier pieces took.
                return tail.len() >= piece.len() && tail.ends_with(piece.as_str());
            } else {
                match tail.find(piece.as_str()) {
                    Some(found) => at += found + piece.len(),
                    None => return false,
                }
            }
        }
        // Every piece found; an open end takes the rest.
        self.open_end || at == name.len()
    }
}

impl Pattern {
    /// Reads one pattern: `""` is any stream, `~...` an expression (counted
    /// against `budget`), a text with `*` a glob, anything else a stream name.
    pub fn parse(text: &str, budget: &mut RegexBudget) -> Result<Self, PatternError> {
        if text.len() > MAX_PATTERN_BYTES {
            return Err(PatternError::TooLong);
        }
        if text.is_empty() {
            return Ok(Self::Any);
        }
        if let Some(expression) = text.strip_prefix('~') {
            if budget.0 == 0 {
                return Err(PatternError::TooManyRegexes);
            }
            let pattern = PathPattern::compile(expression).map_err(PatternError::Regex)?;
            budget.0 -= 1;
            return Ok(Self::Regex(pattern));
        }
        if text.contains('*') {
            return Glob::parse(text).map(Self::Glob);
        }
        validate_stream_name(text).map_err(|_| PatternError::BadName)?;
        Ok(Self::Exact(text.to_owned()))
    }

    /// Whether every name is covered, as far as the pattern's shape says:
    /// none written, or a glob of stars alone. An expression is not read.
    pub fn is_any(&self) -> bool {
        match self {
            Self::Any => true,
            Self::Glob(glob) => glob.pieces.is_empty(),
            Self::Exact(_) | Self::Regex(_) => false,
        }
    }

    /// Whether `name` is covered.
    pub fn matches(&self, name: &str) -> bool {
        match self {
            Self::Any => true,
            Self::Exact(exact) => exact == name,
            Self::Glob(glob) => glob.matches(name),
            Self::Regex(regex) => regex.is_match(name),
        }
    }
}

#[cfg(test)]
#[path = "pattern_tests.rs"]
mod tests;
