//! `PathTable`: every path entry of a configuration, immutable, with
//! MediaMTX's way of finding the entry of a name (plan 3.1, PC2).
//!
//! Selection order (`conf/path.go` `FindPathConf`, measured on 1.21.3): an
//! exact name first; else every regular-expression key, sorted by its text in
//! byte order, the first that matches anywhere in the name wins; `all`,
//! `all_others` and `~^.*$` (one alias) last. A name a client could not have
//! chosen ([`ClientPathName`]) is looked up as an exact name only and never
//! reaches a pattern.
//!
//! A table is never edited: a change builds a new one and [`PathTables`]
//! swaps it; a reader holds the table it started with until it finishes.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, PoisonError, RwLock};

use super::conf::{ConfError, PathConf, PathDefaults, PathPartial, SourceKind};
use super::{ClientPathName, NameError, PathKey, PatternError, validate_stream_name};

/// Most entries (`paths:` keys) in one table.
pub const MAX_ENTRIES: usize = 1024;
/// How much of a key an error shows.
const SHOWN_KEY: usize = 80;

/// Why one entry was refused. The words are MediaMTX's where its rule is the
/// same (plan M2); none holds a source or a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum EntryError {
    /// A name that is not a valid stream name.
    #[error("{0}")]
    Name(NameError),
    /// A regular expression that does not compile within its bounds.
    #[error("invalid regular expression: {0}")]
    Pattern(PatternError),
    /// The merged settings are refused.
    #[error("{0}")]
    Conf(ConfError),
    /// A pattern entry with a static source that is not on demand.
    #[error(
        "a path with a regular expression (or path 'all_others') and a static source must have 'sourceOnDemand' set to true"
    )]
    PatternNeedsOnDemand,
    /// `alwaysAvailable` on a pattern entry.
    #[error("'alwaysAvailable' cannot be used in a path with a regular expression (or path 'all_others')")]
    PatternAlwaysAvailable,
    /// `runOnInit` on a pattern entry.
    #[error(
        "a path with a regular expression (or path 'all_others') does not support option 'runOnInit'; use another path"
    )]
    PatternRunOnInit,
    /// A `$G<n>` in an entry whose key has fewer groups.
    #[error("a source names a group the key does not have (it has {groups})")]
    GroupBeyondPattern {
        /// The groups the key has.
        groups: usize,
    },
}

/// Why a table was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TableError {
    /// More than [`MAX_ENTRIES`] entries.
    #[error("a table holds at most {MAX_ENTRIES} paths")]
    TooManyEntries,
    /// The defaults are refused.
    #[error("pathDefaults: {0}")]
    Defaults(ConfError),
    /// Two of `all`, `all_others` and `~^.*$`.
    #[error("all_others, all and '~^.*$' are aliases")]
    Aliases,
    /// One key twice.
    #[error("path '{key}' is given twice")]
    Duplicate {
        /// The key (cut at 80 bytes).
        key: String,
    },
    /// One entry is refused.
    #[error("invalid path '{key}': {error}")]
    Entry {
        /// The key (cut at 80 bytes).
        key: String,
        /// The refusal.
        error: EntryError,
    },
}

/// A name no entry covers (MediaMTX answers `path 'x' is not configured`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("path is not configured")]
pub struct NotConfigured;

/// How a name was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Via {
    /// The entry's key is the name.
    Exact,
    /// A regular expression matched.
    Pattern,
    /// `all_others`.
    AllOthers,
}

/// One entry of a table.
#[derive(Debug, Clone, PartialEq)]
pub struct PathEntry {
    key: PathKey,
    text: String,
    conf: Arc<PathConf>,
}

impl PathEntry {
    /// The key as the file writes it (`all_others` for the alias).
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The key, parsed.
    pub fn key(&self) -> &PathKey {
        &self.key
    }

    /// The settings.
    pub fn conf(&self) -> &Arc<PathConf> {
        &self.conf
    }

    /// Whether the key is a regular expression or the alias.
    pub fn is_pattern(&self) -> bool {
        !matches!(self.key, PathKey::Exact(_))
    }
}

/// What [`PathTable::find`] returns.
#[derive(Debug, Clone)]
pub struct Found {
    entry: Arc<PathEntry>,
    captures: Vec<String>,
    via: Via,
}

impl Found {
    /// The entry.
    pub fn entry(&self) -> &Arc<PathEntry> {
        &self.entry
    }

    /// Its settings.
    pub fn conf(&self) -> &Arc<PathConf> {
        &self.entry.conf
    }

    /// What the key's groups captured (`$G1` is the first), empty for an
    /// exact name and for the alias.
    pub fn captures(&self) -> &[String] {
        &self.captures
    }

    /// How it was found.
    pub fn via(&self) -> Via {
        self.via
    }
}

/// The settings that apply to a name: its entry's, or the defaults'.
#[derive(Debug, Clone)]
pub struct Effective {
    /// The settings.
    pub conf: Arc<PathConf>,
    /// The captures of the entry's key.
    pub captures: Vec<String>,
    /// The entry, `None` when only the defaults cover the name.
    pub entry: Option<Arc<PathEntry>>,
}

/// An immutable table of entries.
#[derive(Debug, Clone)]
pub struct PathTable {
    defaults: Arc<PathConf>,
    by_text: BTreeMap<String, Arc<PathEntry>>,
    exact: HashMap<String, Arc<PathEntry>>,
    patterns: Vec<Arc<PathEntry>>,
    all_others: Option<Arc<PathEntry>>,
}

fn shown(key: &str) -> String {
    key.chars()
        .scan(0usize, |used, c| {
            *used += c.len_utf8();
            (*used <= SHOWN_KEY).then_some(c)
        })
        .collect()
}

fn is_alias(key: &str) -> bool {
    matches!(key, "all" | "all_others" | "~^.*$")
}

impl PathTable {
    /// A table with no entry: every name is covered by the defaults alone.
    pub fn empty(defaults: &PathDefaults) -> Result<Self, TableError> {
        Self::build(defaults, &[])
    }

    /// Builds the table of `entries` (key as written, what the entry says)
    /// over `defaults`. Fails on the first entry refused, in the order given.
    pub fn build(defaults: &PathDefaults, entries: &[(String, PathPartial)]) -> Result<Self, TableError> {
        if entries.len() > MAX_ENTRIES {
            return Err(TableError::TooManyEntries);
        }
        let default_conf = Arc::new(defaults.conf().map_err(TableError::Defaults)?);
        if entries.iter().filter(|(key, _)| is_alias(key)).count() > 1 {
            return Err(TableError::Aliases);
        }
        let mut table = Self {
            defaults: default_conf,
            by_text: BTreeMap::new(),
            exact: HashMap::new(),
            patterns: Vec::new(),
            all_others: None,
        };
        for (key, partial) in entries {
            let fail = |error: EntryError| TableError::Entry { key: shown(key), error };
            let parsed = PathKey::parse(key).map_err(|e| fail(EntryError::Pattern(e)))?;
            if let PathKey::Exact(name) = &parsed {
                validate_stream_name(name).map_err(|e| fail(EntryError::Name(e)))?;
            }
            let conf = PathConf::new(defaults, partial).map_err(|e| fail(EntryError::Conf(e)))?;
            check_for_key(&parsed, &conf).map_err(fail)?;
            let text = parsed.text();
            if table.by_text.contains_key(&text) {
                return Err(TableError::Duplicate { key: shown(key) });
            }
            let entry = Arc::new(PathEntry { key: parsed, text: text.clone(), conf: Arc::new(conf) });
            match &entry.key {
                PathKey::Exact(name) => {
                    table.exact.insert(name.clone(), Arc::clone(&entry));
                }
                PathKey::Pattern(_) => table.patterns.push(Arc::clone(&entry)),
                PathKey::AllOthers => table.all_others = Some(Arc::clone(&entry)),
            }
            table.by_text.insert(text, entry);
        }
        table.patterns.sort_by(|a, b| a.key.order(&b.key));
        Ok(table)
    }

    /// The settings every name starts from.
    pub fn defaults(&self) -> &Arc<PathConf> {
        &self.defaults
    }

    /// How many entries.
    pub fn len(&self) -> usize {
        self.by_text.len()
    }

    /// Whether there is no entry.
    pub fn is_empty(&self) -> bool {
        self.by_text.is_empty()
    }

    /// The entries in the order of their keys' text.
    pub fn entries(&self) -> impl Iterator<Item = &Arc<PathEntry>> {
        self.by_text.values()
    }

    /// The entries in the order a lookup tries them: the exact names (in the
    /// order of their text: a name is found by itself, so the order only
    /// reads well), then the patterns as [`Self::find`] tries them, then the
    /// alias that covers every other name.
    pub fn in_match_order(&self) -> impl Iterator<Item = &Arc<PathEntry>> {
        let exact = self.by_text.values().filter(|entry| matches!(entry.key, PathKey::Exact(_)));
        exact.chain(self.patterns.iter()).chain(self.all_others.iter())
    }

    /// The entry written under `key` (`all` finds `all_others`).
    pub fn entry(&self, key: &str) -> Option<&Arc<PathEntry>> {
        self.by_text.get(if is_alias(key) { "all_others" } else { key })
    }

    /// Finds the entry that serves `name`.
    pub fn find(&self, name: &str) -> Result<Found, NotConfigured> {
        if let Some(entry) = self.exact.get(name) {
            return Ok(Found { entry: Arc::clone(entry), captures: Vec::new(), via: Via::Exact });
        }
        if ClientPathName::parse(name).is_err() {
            return Err(NotConfigured);
        }
        for entry in &self.patterns {
            if let PathKey::Pattern(pattern) = &entry.key
                && let Some(captures) = pattern.captures(name)
            {
                return Ok(Found { entry: Arc::clone(entry), captures, via: Via::Pattern });
            }
        }
        match &self.all_others {
            Some(entry) => Ok(Found { entry: Arc::clone(entry), captures: Vec::new(), via: Via::AllOthers }),
            None => Err(NotConfigured),
        }
    }

    /// The settings in force for `name`: its entry's, or the defaults'.
    pub fn effective(&self, name: &str) -> Effective {
        match self.find(name) {
            Ok(found) => {
                Effective { conf: Arc::clone(found.conf()), captures: found.captures, entry: Some(found.entry) }
            }
            Err(NotConfigured) => Effective { conf: Arc::clone(&self.defaults), captures: Vec::new(), entry: None },
        }
    }
}

/// The rules that depend on the key an entry sits under.
fn check_for_key(key: &PathKey, conf: &PathConf) -> Result<(), EntryError> {
    let groups = match key {
        PathKey::Pattern(pattern) => pattern.groups(),
        PathKey::Exact(_) | PathKey::AllOthers => 0,
    };
    if conf.sources().iter().any(|source| source.names_missing_group(groups)) {
        return Err(EntryError::GroupBeyondPattern { groups });
    }
    if matches!(key, PathKey::Exact(_)) {
        return Ok(());
    }
    if matches!(conf.source, SourceKind::Sources(_)) && conf.on_demand != Some(true) {
        return Err(EntryError::PatternNeedsOnDemand);
    }
    if conf.slot("alwaysAvailable").and_then(|value| value.as_bool()) == Some(true) {
        return Err(EntryError::PatternAlwaysAvailable);
    }
    if conf.slot_is_set("runOnInit") {
        return Err(EntryError::PatternRunOnInit);
    }
    Ok(())
}

/// The holder of the table in force: a reader takes the `Arc` and works on
/// it; a change swaps the whole table, and the lock is held for the swap
/// alone, never across an await.
#[derive(Debug)]
pub struct PathTables {
    current: RwLock<Arc<PathTable>>,
}

impl PathTables {
    /// Holds `table`.
    pub fn new(table: PathTable) -> Self {
        Self { current: RwLock::new(Arc::new(table)) }
    }

    /// The table in force now.
    pub fn current(&self) -> Arc<PathTable> {
        Arc::clone(&self.current.read().unwrap_or_else(PoisonError::into_inner))
    }

    /// Puts `table` in force and returns the one it replaces.
    pub fn swap(&self, table: PathTable) -> Arc<PathTable> {
        std::mem::replace(&mut *self.current.write().unwrap_or_else(PoisonError::into_inner), Arc::new(table))
    }
}

#[cfg(test)]
#[path = "table_tests.rs"]
mod tests;
