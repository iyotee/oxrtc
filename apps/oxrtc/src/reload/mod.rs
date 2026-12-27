//! The reload engine (PLAN-F22-CONFIG.md, stream `cfgrl`, step `F22RL1`):
//! transactional, per component, with a report. `POST /api/reload` and
//! SIGHUP and the file watcher (`watch`, `F22RL2`) all ask the same
//! [`Engine`] to read the configuration again and apply what changed, never
//! stopping a thing a change does not touch.
//!
//! - [`oxrtc_api::config::key_paths`] diffs two merged documents by key path
//!   and says who answers for each path.
//! - A [`Component`] is a part of the running server that can take a change
//!   live. It claims key paths by [`Component::prefixes`], validates and
//!   builds what a change asks for in [`Component::prepare`] (nothing visible
//!   yet), and makes it visible in [`Prepared::commit`] (which cannot fail as
//!   a whole: a part of it that is refused is reported, not undone). This is
//!   the registration point other lanes use: F10's publish diff, F19's
//!   recording manager, WHIP's and SRT's listeners
//!   (`docs/ARCHITECTURE.md`, "Contracts for other lanes").
//! - [`Engine`] loads and validates the candidate (a candidate that fails
//!   anything changes NOTHING), asks each component its share, and reports.
//!   A key no component claims is "pending restart".
//! - [`watch`] polls the files and asks for a reload when one changed and
//!   stayed changed; [`track`] is its decision, with no clock or file system.
//! - [`streams`] and [`log`] are the first two components; [`serve`] is the
//!   task that owns the engine for the life of one [`crate::App`].

mod api_settings;
mod engine;
mod limits;
mod log;
mod serve;
mod streams;
mod track;
mod watch;

use std::sync::Arc;

use oxrtc_api::config::Config;

pub use api_settings::ApiSettingsComponent;
pub use engine::Engine;
pub use limits::LimitsComponent;
pub use log::{CommitLog, LogComponent};
pub use serve::{Watching, serve};
pub use streams::StreamsComponent;
pub use watch::{WatchComponent, WatchSettings, Watcher};

/// What asked for a reload, named in its report's `trigger`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    /// SIGHUP (Unix).
    Signal,
    /// `POST /api/reload`.
    Api,
    /// A configuration file changed (`app.watch`).
    Watch,
}

impl Trigger {
    /// The word a report carries.
    pub fn label(self) -> &'static str {
        match self {
            Self::Signal => "signal",
            Self::Api => "api",
            Self::Watch => "watch",
        }
    }
}

/// What a component is asked to do.
pub struct Change {
    /// The key paths that moved under its prefixes: informational, and
    /// non-empty even for a retry (the prefixes themselves then). The truth
    /// is the two configurations, which a component reads its own section of.
    pub keys: Vec<String>,
    /// The configuration this component last committed against: the file's
    /// side of the "file to file" delta, never the running state.
    pub old: Arc<Config>,
    /// The candidate.
    pub new: Arc<Config>,
}

/// One refusal inside a commit: which key, and why (redacted).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// The key path the refusal is about (`streams.garden`).
    pub key: String,
    /// Why, as [`oxrtc_core::spec::redact`] leaves it.
    pub error: String,
}

/// What a commit did.
#[derive(Debug, Default)]
pub struct Applied {
    /// The parts that were refused: the others took effect.
    pub refused: Vec<Refusal>,
    /// What the component is now at, when that is not the candidate (a
    /// refused stream stays at its old entry, so that the next reload tries
    /// it again). `None`: the candidate.
    pub baseline: Option<Arc<Config>>,
}

/// What [`Component::prepare`] built, not yet visible.
pub trait Prepared: Send {
    /// Makes it visible. Whatever could be refused as a whole was refused in
    /// `prepare`; a part refused here is named in the result and the rest
    /// still takes effect.
    fn commit(self: Box<Self>) -> Applied;
}

/// A part of the running server a reload can change without stopping it.
///
/// `prepare` must have no visible effect, be cheap when nothing moved for
/// it, and be safe to call again with the same candidate: the engine asks a
/// component again at the next reload whenever its last commit was refused
/// in whole or in part, whether or not the file changed again.
pub trait Component: Send {
    /// Named in a report's `failed.component`.
    fn name(&self) -> &'static str;
    /// The key paths it answers for (`&["streams"]`, `&["log.level"]`): every
    /// changed path equal to one or under one is its own. The first
    /// registered component to claim a path has it.
    fn prefixes(&self) -> &'static [&'static str];
    /// Validates and builds what `change` asks for. `Err` (redacted) keeps
    /// the component exactly as it was.
    fn prepare(&self, change: &Change) -> Result<Box<dyn Prepared>, String>;
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod watch_tests;
