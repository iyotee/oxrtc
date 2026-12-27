//! The VALUES the process knows to be secrets: what a configuration file got
//! from `${NAME}`, from its `env:` section or from `$CREDENTIALS_DIRECTORY`,
//! and the passwords and tokens the configuration holds.
//!
//! [`crate::spec::redact`] hides a secret by where it stands (the user
//! information of a URL, a query key named like one). A value that was typed
//! into a variable can stand anywhere - in an error text, in a log line a
//! library wrote - so it is hidden by what it IS: [`register`] a value once and
//! [`scrub_values`] replaces it by `***` in any text, longest value first.
//!
//! go2rtc keeps the same list (`creds.AddSecret`) and replaces with a
//! `strings.Replacer` built again after each addition; here the matcher is one
//! table of four-byte prefixes, rebuilt only when the set changes, so a text
//! is read once whatever the number of values.
//!
//! Bounds: a value of at least [`MIN_LEN`] bytes (a shorter one would hide
//! half of every message), at most [`MAX_VALUES`] values of at most
//! [`MAX_LEN`] bytes. The one that does not fit is refused and said, never
//! dropped silently.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, PoisonError, RwLock};

/// The shortest value that is hidden everywhere.
pub const MIN_LEN: usize = 4;
/// The longest value kept (a certificate is not a credential).
pub const MAX_LEN: usize = 4096;
/// How many values are kept.
pub const MAX_VALUES: usize = 512;

/// What [`register`] did with a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Registered {
    /// Kept, and hidden from now on.
    Added,
    /// Already kept.
    Known,
    /// Shorter than [`MIN_LEN`]: not kept, it would hide too much.
    TooShort,
    /// Longer than [`MAX_LEN`] bytes: not kept.
    TooLong,
    /// [`MAX_VALUES`] are kept already: not kept, and the caller says so.
    Full,
}

/// The values, and the table that finds them in a text.
#[derive(Default)]
struct Set {
    /// Every value, in the order they came.
    values: Vec<Arc<str>>,
    /// The first four bytes of a value, to the values that start with them,
    /// the longest first.
    by_prefix: HashMap<[u8; MIN_LEN], Vec<Arc<str>>>,
}

impl Set {
    fn add(&mut self, value: &str) -> Registered {
        if value.len() < MIN_LEN {
            return Registered::TooShort;
        }
        if value.len() > MAX_LEN {
            return Registered::TooLong;
        }
        if self.values.iter().any(|known| &**known == value) {
            return Registered::Known;
        }
        if self.values.len() >= MAX_VALUES {
            return Registered::Full;
        }
        let value: Arc<str> = Arc::from(value);
        self.values.push(Arc::clone(&value));
        if let Some(prefix) = prefix_of(value.as_bytes()) {
            let bucket = self.by_prefix.entry(prefix).or_default();
            bucket.push(value);
            bucket.sort_by_key(|v| std::cmp::Reverse(v.len()));
        }
        Registered::Added
    }

    fn scrub<'a>(&self, text: &'a str) -> Cow<'a, str> {
        if self.values.is_empty() {
            return Cow::Borrowed(text);
        }
        let bytes = text.as_bytes();
        let mut out: Option<String> = None;
        let (mut copied, mut at) = (0, 0);
        while at + MIN_LEN <= bytes.len() {
            let hit =
                prefix_of(bytes.get(at..).unwrap_or_default()).and_then(|prefix| self.by_prefix.get(&prefix)).and_then(
                    |bucket| bucket.iter().find(|v| bytes.get(at..).is_some_and(|rest| rest.starts_with(v.as_bytes()))),
                );
            let Some(value) = hit else {
                at += 1;
                continue;
            };
            let hidden = out.get_or_insert_with(|| String::with_capacity(text.len()));
            hidden.push_str(text.get(copied..at).unwrap_or_default());
            hidden.push_str("***");
            at += value.len();
            copied = at;
        }
        match out {
            Some(mut hidden) => {
                hidden.push_str(text.get(copied..).unwrap_or_default());
                Cow::Owned(hidden)
            }
            None => Cow::Borrowed(text),
        }
    }
}

fn prefix_of(bytes: &[u8]) -> Option<[u8; MIN_LEN]> {
    bytes.get(..MIN_LEN)?.try_into().ok()
}

static VALUES: RwLock<Option<Arc<Set>>> = RwLock::new(None);

/// Keeps `value` to be hidden by [`scrub_values`] from now on. Never fails:
/// what it did is the answer.
pub fn register(value: &str) -> Registered {
    let mut guard = VALUES.write().unwrap_or_else(PoisonError::into_inner);
    let current = guard.get_or_insert_with(Default::default);
    // The set is rebuilt only when it changes, and a reader holding the old
    // one is never blocked by it.
    let mut next = Set { values: current.values.clone(), by_prefix: current.by_prefix.clone() };
    let result = next.add(value);
    if result == Registered::Added {
        *guard = Some(Arc::new(next));
    }
    result
}

/// `text` with every registered value replaced by `***`, the longest first.
/// Borrowed (nothing copied) when none is in it, which is the usual case.
pub fn scrub_values(text: &str) -> Cow<'_, str> {
    let set = VALUES.read().unwrap_or_else(PoisonError::into_inner).clone();
    match set {
        Some(set) => set.scrub(text),
        None => Cow::Borrowed(text),
    }
}

/// How many values are kept.
pub fn count() -> usize {
    VALUES.read().unwrap_or_else(PoisonError::into_inner).as_ref().map_or(0, |set| set.values.len())
}

#[cfg(test)]
#[path = "secret_values_tests.rs"]
mod tests;
