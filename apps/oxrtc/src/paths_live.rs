//! The path table the API edits, applied to the running server (N-PATHS-REGEX
//! PA3 review).
//!
//! [`oxrtc_api::MemoryPaths`] keeps a table and applies it to nothing: an entry
//! added through `/api/paths/config` was listed, the dry run called it served,
//! and no client could play it. MediaMTX applies such a change at once, and so
//! does this: the two sections are read again by [`crate::paths::plan`] (the
//! rules of the start, so the API refuses what the file would be refused for),
//! the hub gets the new table ([`Hub::set_paths`]: a pattern's streams that no
//! longer stand are closed), and the entries that are streams of their own are
//! created, repointed or removed.
//!
//! A stream the file's `streams:` or `PUT /api/streams` made is never touched.
//! What a change does not reach yet is the settings of a stream that stays
//! (PC4), and nothing is written to the file (PF5).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use oxrtc_api::config::{Config, PathsSection};
use oxrtc_api::{ApiState, PathsBackend, PathsFailure};
use oxrtc_core::Hub;
use oxrtc_core::paths::Origin;
use tokio_util::sync::CancellationToken;

use crate::paths::Plan;

/// A stream an entry of `paths:` is, as it was last applied.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    sources: Vec<String>,
    /// `sourceOnDemand: no`: held from the start, without a reader.
    held: bool,
}

#[derive(Debug)]
struct State {
    section: PathsSection,
    made: BTreeMap<String, Entry>,
}

/// The backend of `/api/paths/config`: see the module's text.
pub(crate) struct LivePaths {
    hub: Arc<Hub>,
    /// The configuration the server started with.
    base: Config,
    state: Mutex<State>,
    /// What holds a source open; set once the API exists.
    holds: OnceLock<(ApiState, CancellationToken)>,
}

impl std::fmt::Debug for LivePaths {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LivePaths")
    }
}

/// The streams `plan` makes of `paths:` alone: those of `streams:` are not the
/// table's to change.
fn entries(config: &Config, plan: &Plan) -> BTreeMap<String, Entry> {
    plan.streams
        .iter()
        .filter(|(name, _)| !config.streams.iter().any(|(literal, _)| literal == name))
        .map(|(name, sources)| {
            let held = plan.held.contains(name) && !config.preload.iter().any(|(preloaded, _)| preloaded == name);
            (name.clone(), Entry { sources: sources.clone(), held })
        })
        .collect()
}

impl LivePaths {
    /// The table of `config` as `plan` applied it at start.
    #[must_use]
    pub(crate) fn new(hub: Arc<Hub>, config: &Config, plan: &Plan) -> Self {
        let state = State { section: config.paths.clone(), made: entries(config, plan) };
        Self { hub, base: config.clone(), state: Mutex::new(state), holds: OnceLock::new() }
    }

    /// Gives it the API's holds, for the entries with `sourceOnDemand: no`.
    pub(crate) fn attach(&self, api: ApiState, stop: CancellationToken) {
        let _ = self.holds.set((api, stop));
    }

    fn hold(&self, name: &str, hold: bool) {
        let Some((api, stop)) = self.holds.get() else { return };
        if hold {
            api.hold_preloads(vec![(name.to_owned(), String::new())], stop);
        } else {
            api.release_preload(name);
        }
    }

    fn apply(&self, state: &mut State, section: &PathsSection) -> Result<(), PathsFailure> {
        let mut config = self.base.clone();
        config.paths = section.clone();
        let plan = crate::paths::plan(&config).map_err(|message| PathsFailure { status: 400, message })?;
        let mut wanted = entries(&config, &plan);
        if let Some(table) = &plan.table {
            self.hub.set_paths(Arc::clone(table));
        }
        for (name, old) in state.made.iter().filter(|(name, _)| !wanted.contains_key(*name)) {
            if old.held {
                self.hold(name, false);
            }
            self.hub.remove(name);
        }
        let mut left = Vec::new();
        for (name, new) in &wanted {
            let old = state.made.get(name);
            if old == Some(new) {
                continue;
            }
            // A stream of this name that no entry made is someone else's.
            if old.is_none() && self.hub.origin(name) == Some(Origin::Written) {
                left.push(name.clone());
                continue;
            }
            if old.is_none_or(|old| old.sources != new.sources)
                && let Err(error) = self.hub.upsert(name, &new.sources)
            {
                let reason = oxrtc_core::spec::redact(&error.to_string());
                tracing::warn!(stream = %name, "paths: refused: {reason}");
                left.push(name.clone());
                continue;
            }
            if old.is_some_and(|old| old.held) != new.held {
                self.hold(name, new.held);
            }
        }
        for name in left {
            wanted.remove(&name);
        }
        state.made = wanted;
        Ok(())
    }
}

impl PathsBackend for LivePaths {
    fn current(&self) -> PathsSection {
        self.state.lock().unwrap_or_else(PoisonError::into_inner).section.clone()
    }

    fn update(
        &self,
        next: &mut dyn FnMut(&PathsSection) -> Result<PathsSection, PathsFailure>,
    ) -> Result<(), PathsFailure> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let section = next(&state.section)?;
        self.apply(&mut state, &section)?;
        state.section = section;
        Ok(())
    }
}
