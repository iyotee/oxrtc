//! The table of path entries the path API changes (N-PATHS-REGEX PA2): MediaMTX's
//! `AddPath`, `PatchPath`, `ReplacePath`, `RemovePath` and `PatchPathDefaults`
//! (`internal/conf/conf.go`), as functions of a [`PathsSection`].
//!
//! A change builds the next section from the current one, checks the whole of
//! it with the rules the file is checked with, and only then hands it to the
//! [`PathsBackend`]: a change that fails changes nothing (MediaMTX 1.21.3 keeps
//! a failed patch in the running configuration and refuses every later change
//! with its error, measured on the binary; oxrtc does not).
//!
//! What applies a section to the streams is the backend's: the binary's hands
//! it to the hub (`apps/oxrtc/src/paths_live.rs`, D250); [`MemoryPaths`] keeps
//! the table and applies nothing, which is what the routes' tests run on.

use std::sync::{Mutex, PoisonError};

use oxrtc_core::paths::PathPattern;

use crate::config::{
    MAX_PATH_ENTRIES, MAX_PATH_NAME_BYTES, NameKind, PathPartial, PathsSection, check_path_name, check_paths, name_kind,
};
use crate::paths_conf_json::{message, read_body};

/// A change that was refused: the HTTP status and MediaMTX's kind of words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathsFailure {
    /// The status to answer (`400`, `404`, `500`).
    pub status: u16,
    /// What went wrong; never a value of the request.
    pub message: String,
}

impl PathsFailure {
    pub(crate) fn bad(message: impl Into<String>) -> Self {
        Self { status: 400, message: message.into() }
    }

    pub(crate) fn missing(message: &str) -> Self {
        Self { status: 404, message: message.to_owned() }
    }
}

/// What holds the table in force and applies a new one.
pub trait PathsBackend: Send + Sync {
    /// The table in force.
    fn current(&self) -> PathsSection;

    /// Builds the next table from the current one with `next`, then applies it:
    /// all under one lock, so that two changes never both start from the same
    /// table. `next` refusing, or the application failing, leaves the table as
    /// it was.
    ///
    /// # Errors
    /// What `next` or the application refused.
    fn update(
        &self,
        next: &mut dyn FnMut(&PathsSection) -> Result<PathsSection, PathsFailure>,
    ) -> Result<(), PathsFailure>;
}

/// A table kept in memory: the backend where nothing applies the paths to streams.
#[derive(Debug, Default)]
pub struct MemoryPaths(Mutex<PathsSection>);

impl MemoryPaths {
    /// A table holding `section`.
    #[must_use]
    pub fn new(section: PathsSection) -> Self {
        Self(Mutex::new(section))
    }
}

impl PathsBackend for MemoryPaths {
    fn current(&self) -> PathsSection {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn update(
        &self,
        next: &mut dyn FnMut(&PathsSection) -> Result<PathsSection, PathsFailure>,
    ) -> Result<(), PathsFailure> {
        let mut held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        *held = next(&held)?;
        Ok(())
    }
}

/// What a request asks of the table.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Change<'a> {
    /// `POST`: a new entry (`path already exists` when it is there).
    Add(&'a str, &'a [u8]),
    /// `PATCH`: the keys given, on an entry that is there.
    Patch(&'a str, &'a [u8]),
    /// `PUT`: the entry as the body says, the rest from the defaults.
    Replace(&'a str, &'a [u8]),
    /// `DELETE`.
    Remove(&'a str),
    /// `PATCH /api/paths/defaults`.
    PatchDefaults(&'a [u8]),
}

/// The name an entry is kept under: `all` and `~^.*$` are `all_others`.
///
/// # Errors
/// MediaMTX's `invalid path name '...': <rule>`, or why the pattern is not one.
pub(crate) fn canonical(name: &str) -> Result<String, PathsFailure> {
    if name.len() > MAX_PATH_NAME_BYTES {
        return Err(PathsFailure::bad(format!("a name or pattern of at most {MAX_PATH_NAME_BYTES} bytes")));
    }
    match name_kind(name) {
        NameKind::AllOthers => Ok("all_others".to_owned()),
        NameKind::Pattern => {
            PathPattern::parse(name).map_err(|e| PathsFailure::bad(format!("invalid regular expression: {e}")))?;
            Ok(name.to_owned())
        }
        NameKind::Plain => match check_path_name(name) {
            Ok(()) => Ok(name.to_owned()),
            Err(rule) => {
                let shown: String = name.chars().take(64).collect();
                Err(PathsFailure::bad(format!("invalid path name '{shown}': {rule}")))
            }
        },
    }
}

/// Where an entry of that (canonical) name is: `all`, `all_others` and `~^.*$`
/// are one entry whichever way the file wrote it.
fn position(section: &PathsSection, name: &str) -> Option<usize> {
    let everything = name_kind(name) == NameKind::AllOthers;
    section
        .entries
        .iter()
        .position(|(existing, _)| existing == name || (everything && name_kind(existing) == NameKind::AllOthers))
}

/// The table after `change`, or why not.
pub(crate) fn apply(section: &PathsSection, change: Change<'_>) -> Result<PathsSection, PathsFailure> {
    let mut next = section.clone();
    match change {
        Change::Add(name, body) => {
            let name = canonical(name)?;
            if position(section, &name).is_some() {
                return Err(PathsFailure::bad("path already exists"));
            }
            let entry = read_body(body, None).map_err(PathsFailure::bad)?;
            insert(&mut next, name, entry)?;
        }
        Change::Patch(name, body) => {
            let name = canonical(name)?;
            let at = position(section, &name).ok_or_else(|| PathsFailure::missing("path not found"))?;
            let old = section.entries.get(at).map(|(_, entry)| entry);
            let given = read_body(body, old).map_err(PathsFailure::bad)?;
            if let Some((_, entry)) = next.entries.get_mut(at) {
                entry.merge(&given);
            }
        }
        Change::Replace(name, body) => {
            let name = canonical(name)?;
            let old = position(section, &name).and_then(|at| section.entries.get(at)).map(|(_, e)| e);
            let entry = read_body(body, old).map_err(PathsFailure::bad)?;
            match position(section, &name).and_then(|at| next.entries.get_mut(at)) {
                Some((_, slot)) => *slot = entry,
                None => insert(&mut next, name, entry)?,
            }
        }
        Change::Remove(name) => {
            let name = canonical(name)?;
            let at = position(section, &name).ok_or_else(|| PathsFailure::missing("path not found"))?;
            next.entries.remove(at);
        }
        Change::PatchDefaults(body) => {
            let given = read_body(body, Some(&section.defaults)).map_err(PathsFailure::bad)?;
            next.defaults.merge(&given);
        }
    }
    check_paths(&next).map_err(|e| PathsFailure::bad(message(e)))?;
    Ok(next)
}

fn insert(section: &mut PathsSection, name: String, entry: PathPartial) -> Result<(), PathsFailure> {
    if section.entries.len() >= MAX_PATH_ENTRIES {
        return Err(PathsFailure::bad(format!("at most {MAX_PATH_ENTRIES} paths")));
    }
    section.entries.push((name, entry));
    Ok(())
}

#[cfg(test)]
#[path = "paths_store_tests.rs"]
mod tests;
