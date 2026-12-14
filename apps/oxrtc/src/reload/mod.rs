//! The reload engine (PLAN-F22-CONFIG.md, stream `cfgrl`, step `F22RL1`):
//! transactional, per component, with a report. `POST /api/reload`, SIGHUP
//! and the watcher (`F22RL2`, not yet landed) all ask the same [`Engine`] to
//! read the configuration file again and apply what changed, never stopping
//! the server to do it.
//!
//! What this step builds, and what it stands in for until the rest of the
//! stream lands:
//! - [`plan`] diffs two loaded trees by key path and gives an unclassified
//!   one [`plan::ReloadClass::Restart`] - `cfgky`'s registry (`F22KY1`)
//!   replaces its `classify` table without changing this module.
//! - [`streams`] is the first [`Component`]: the file-to-file delta of
//!   `streams:`, the contract `F10`'s `apply_publish_diff` and `F19`'s
//!   `Manager::reconcile` register against once they exist. A `Component`
//!   claims key paths by [`Component::prefixes`]; its [`Component::prepare`]
//!   validates and builds without anything visible yet; its
//!   [`Prepared::commit`] is infallible. A component whose `prepare` fails
//!   keeps its last-applied configuration and is asked again at *every*
//!   next reload - not only one the file changed for - until it moves (4.4,
//!   F22RL1's "transactional, per component"); the others still commit.
//! - [`Engine::load`] reads and parses the configuration file itself: a
//!   small stand-in for `cfgld`'s pipeline (`F22LD1`'s `Loaded`, sources,
//!   `${}` expansion, environment overrides), which is not built yet. One
//!   file, the same one `GET /api`'s `config_path` names; `F22LD1` and
//!   `F22RL7`'s sweep are where this grows into the real multi-source
//!   pipeline (tracked in `docs/ROADMAP.md`, F22-CONFIG).
//!
//! What is deliberately not here: the watcher (`F22RL2`), the live settings
//! cells (`F22RL3`, `F22RL4`), listener rebinding (`F22RL5`) - `streams.*`
//! is the only prefix that need not fall back to [`plan::ReloadClass::Restart`],
//! because it is the only one with a component to claim it.

mod streams;

pub mod plan;

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use oxrtc_api::config::Config;
use oxrtc_api::reload_routes::{ReloadFailure, ReloadReport, ReloadSourceStamp};
use oxrtc_core::Hub;
use serde_norway::Value;

pub(crate) use streams::StreamsComponent;

/// At most this many reports kept ([`ReloadReport`]'s own "the last 16" -
/// `GET /api/reload` and the [`Reports`] ring share the number).
pub const REPORTS_KEPT: usize = 16;

/// What asked for a reload, named in its [`ReloadReport::trigger`]
/// (`F22RL1`'s `Signal` and `Api`; `Watch` is `F22RL2`'s, reserved here so
/// that the report's words do not change under it; `ApiConfig` is
/// `POST`/`PATCH /api/config`'s own reload, not yet wired to this engine).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    /// SIGHUP on Unix.
    Signal,
    /// `POST /api/reload`.
    Api,
    /// The watcher noticed a file changed (`F22RL2`).
    Watch,
    /// `POST`/`PATCH /api/config` or the stream routes wrote the file
    /// (`F22RL2`'s note on `config_lock`: not wired to this engine yet).
    ApiConfig,
}

impl Trigger {
    fn label(self) -> &'static str {
        match self {
            Trigger::Signal => "signal",
            Trigger::Api => "api",
            Trigger::Watch => "watch",
            Trigger::ApiConfig => "api-config",
        }
    }
}

/// What changed, for one [`Component`]: the key paths under its own
/// prefixes, and - because reconstructing a typed value from flattened key
/// paths would only duplicate the YAML walker `cfgld` already owns - the
/// whole configuration on each side, so a component reads its own section
/// directly and type-safely (`change.new.streams`, not a `Value` it would
/// have to re-parse).
pub struct Change {
    /// The key paths this component is being asked about, dotted
    /// (`streams.garden[0]`); non-empty even on a forced retry (4.4's
    /// "tried again at the next reload").
    pub keys: Vec<String>,
    /// The configuration this component last committed against.
    pub old: Arc<Config>,
    /// The candidate being loaded.
    pub new: Arc<Config>,
}

/// What a [`Component::prepare`] built, not yet visible: infallible to
/// commit (4.4's "PREPARE... then COMMIT (infallible)").
pub trait Prepared: Send {
    /// Makes it visible. Never fails: everything that could have failed
    /// already did, in `prepare`.
    fn commit(self: Box<Self>);
}

/// A part of the running server a reload may change without stopping it -
/// the registration point other lanes use (F10's `apply_publish_diff`, F19's
/// `Manager::reconcile`, WHIP's and SRT's listeners, PLAN-F22-CONFIG.md
/// 4.4's "Component(name)" class).
///
/// `prepare` must be idempotent and cheap to call with no actual change (the
/// engine may call it again with the same `change.new` after a forced
/// retry); `commit` must not fail.
pub trait Component: Send {
    /// Named in a report's `failed.component` and in [`plan::ReloadClass::Component`].
    fn name(&self) -> &'static str;
    /// The top-level key paths this component claims (`&["streams"]`): every
    /// changed path under one of them is this component's, before
    /// [`plan::classify`] is ever consulted.
    fn prefixes(&self) -> &'static [&'static str];
    /// Validates and builds what `change` asks for; nothing is visible
    /// until the result commits. `Err` keeps the component's last-applied
    /// configuration exactly as it was (the engine retries at the next
    /// reload, whether or not the file changed again).
    fn prepare(&self, change: &Change) -> Result<Box<dyn Prepared>, String>;
}

/// A loaded, validated candidate: the typed configuration and the merged
/// tree [`plan::diff`] reads (a stand-in for `cfgld`'s `Loaded`, see the
/// module doc).
struct Loaded {
    config: Arc<Config>,
    tree: Value,
    warnings: Vec<String>,
}

/// Why [`Engine::load`] refused a candidate: the reload changes nothing.
#[derive(Debug)]
enum LoadError {
    /// No file source is configured at all (an inline-only run): there is
    /// nothing to reload from.
    NoSource,
    /// The file could not be read or parsed, or would not authenticate the
    /// API ([`oxrtc_api::Auth::from_config`], the same check `start_with`
    /// and `POST /api/restart` make before anything changes).
    Refused(String),
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LoadError::NoSource => write!(f, "no configuration file: this server cannot be reloaded"),
            LoadError::Refused(e) => write!(f, "{e}"),
        }
    }
}

/// The reload engine: the file it reads, the components registered against
/// it, and what each last committed against.
pub struct Engine {
    path: Option<PathBuf>,
    components: Vec<Box<dyn Component>>,
    /// The last candidate read and validated (used for `sources.changed`
    /// and the paths no component claims); `None` only when the file could
    /// not even be read once, at construction.
    loaded: Option<Loaded>,
    /// Per component (by [`Component::name`]), the configuration it last
    /// committed against - the retry baseline [`Change::old`] is built
    /// from, independent of `loaded`.
    applied: HashMap<&'static str, Arc<Config>>,
    /// Components whose last `prepare` failed: re-claimed at the next
    /// reload even if nothing in their prefixes changed again.
    last_failed: HashSet<&'static str>,
}

impl Engine {
    /// `path`: the file `GET /api`'s `config_path` names (`None` for an
    /// inline-only run, which cannot be reloaded). Reads it once, best
    /// effort, so that a component registered afterwards starts from what
    /// is actually running rather than an empty baseline; a failure here
    /// changes nothing (every component still starts from
    /// [`Config::default`], and [`Hub::upsert`]'s own idempotence - "the
    /// same entry again changes nothing" - makes the first successful
    /// reload afterwards a safe no-op for streams already running).
    pub fn new(path: Option<PathBuf>) -> Self {
        let mut engine =
            Self { path, components: Vec::new(), loaded: None, applied: HashMap::new(), last_failed: HashSet::new() };
        engine.loaded = engine.load().ok();
        engine
    }

    /// Registers `component`, seeded from the configuration already loaded
    /// (or [`Config::default`] when none could be).
    pub fn register(&mut self, component: Box<dyn Component>) {
        let seed = self.loaded.as_ref().map_or_else(Arc::default, |l| l.config.clone());
        self.applied.entry(component.name()).or_insert(seed);
        self.components.push(component);
    }

    /// The streams component, wired with `hub` (`F22RL1`'s only concrete
    /// `Component`, as the plan asks).
    #[must_use]
    pub fn with_streams(mut self, hub: Arc<Hub>) -> Self {
        self.register(Box::new(StreamsComponent::new(hub)));
        self
    }

    /// Reads and validates the file: `Auth::from_config` first (the same
    /// gate `start_with` and `POST /api/restart` apply), so a candidate that
    /// would leave the API unusable changes nothing (4.4, F22RL1's rule).
    fn load(&self) -> Result<Loaded, LoadError> {
        let path = self.path.as_ref().ok_or(LoadError::NoSource)?;
        let text = std::fs::read_to_string(path).map_err(|e| LoadError::Refused(format!("{}: {e}", path.display())))?;
        if text.len() > oxrtc_api::config::MAX_CONFIG_BYTES {
            return Err(LoadError::Refused(format!(
                "{}: larger than {} bytes",
                path.display(),
                oxrtc_api::config::MAX_CONFIG_BYTES
            )));
        }
        let tree: Value = serde_norway::from_str(&text).map_err(|e| LoadError::Refused(format!("invalid YAML: {e}")))?;
        let (config, warnings) = oxrtc_api::config::parse(&text).map_err(|e| LoadError::Refused(e.to_string()))?;
        oxrtc_api::Auth::from_config(&config.api).map_err(|e| LoadError::Refused(e.to_string()))?;
        Ok(Loaded { config: Arc::new(config), tree, warnings })
    }

    /// One reload attempt. `check`: everything runs but no [`Prepared`]
    /// ever commits (`POST /api/reload?check`). Blocking (file read, YAML
    /// parse): call through `tokio::task::spawn_blocking`, as
    /// `POST /api/restart` already does for the same reasons.
    pub fn run(&mut self, trigger: Trigger, check: bool) -> ReloadReport {
        let start = Instant::now();
        let candidate = match self.load() {
            Ok(candidate) => candidate,
            Err(error) => {
                return ReloadReport {
                    at: unix_millis(),
                    trigger: trigger.label().into(),
                    ok: false,
                    elapsed_ms: elapsed_ms(start),
                    applied: Vec::new(),
                    pending_restart: Vec::new(),
                    failed: Vec::new(),
                    warnings: vec![error.to_string()],
                    sources: self.path.as_ref().map(|p| vec![source_stamp(p, false)]).unwrap_or_default(),
                };
            }
        };
        let previous_tree = self.loaded.as_ref().map_or(Value::Null, |l| l.tree.clone());
        let sources_changed = previous_tree != candidate.tree;
        let sources = self.path.as_ref().map(|p| vec![source_stamp(p, sources_changed)]).unwrap_or_default();
        let mut remaining: std::collections::BTreeSet<String> = plan::diff(&previous_tree, &candidate.tree).into_iter().collect();
        let mut applied_paths = Vec::new();
        let mut failed = Vec::new();
        let mut still_failed = HashSet::new();
        for component in &self.components {
            let mut claimed: Vec<String> =
                remaining.iter().filter(|p| component.prefixes().iter().any(|pre| plan::under(p, pre))).cloned().collect();
            for p in &claimed {
                remaining.remove(p);
            }
            let retrying = self.last_failed.contains(component.name());
            if claimed.is_empty() {
                if !retrying {
                    continue;
                }
                // Nothing changed in the file, but the last attempt failed:
                // tried again regardless (4.4's rule), named by the
                // component's own prefixes since no path actually moved.
                claimed = component.prefixes().iter().map(|p| (*p).to_string()).collect();
            }
            let baseline = self.applied.get(component.name()).cloned().unwrap_or_default();
            let change = Change { keys: claimed.clone(), old: baseline, new: candidate.config.clone() };
            match component.prepare(&change) {
                Ok(prepared) => {
                    if !check {
                        prepared.commit();
                        self.applied.insert(component.name(), candidate.config.clone());
                    }
                    applied_paths.extend(claimed);
                }
                Err(error) => {
                    still_failed.insert(component.name());
                    failed.push(ReloadFailure { component: component.name().into(), keys: claimed, error });
                }
            }
        }
        self.last_failed = still_failed;
        // What is left: no component claims it, or `plan::classify` would
        // give it a class no applier answers to yet - either way, 4.4's
        // default: named, never half applied.
        let pending_restart: Vec<String> = remaining.into_iter().collect();
        applied_paths.sort();
        let warnings = candidate.warnings.clone();
        self.loaded = Some(candidate);
        ReloadReport {
            at: unix_millis(),
            trigger: trigger.label().into(),
            ok: true,
            elapsed_ms: elapsed_ms(start),
            applied: applied_paths,
            pending_restart,
            failed,
            warnings,
            sources,
        }
    }
}

fn elapsed_ms(start: Instant) -> u64 {
    u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX)
}

fn unix_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn source_stamp(path: &std::path::Path, changed: bool) -> ReloadSourceStamp {
    ReloadSourceStamp { path: path.display().to_string(), changed }
}

/// At most [`REPORTS_KEPT`] reports, oldest first dropped - what `GET
/// /api/reload` answers from, filled by the task that owns the [`Engine`]
/// (`apps/oxrtc/src/app.rs`'s reload task, not this module: the ring is
/// shared with [`oxrtc_api::ApiState`], which the engine must not depend on).
#[derive(Default)]
pub struct Reports(VecDeque<ReloadReport>);

impl Reports {
    /// Keeps `report`, dropping the oldest past [`REPORTS_KEPT`].
    pub fn push(&mut self, report: ReloadReport) {
        self.0.push_back(report);
        while self.0.len() > REPORTS_KEPT {
            self.0.pop_front();
        }
    }

    /// The most recent report, if any ran yet.
    pub fn last(&self) -> Option<&ReloadReport> {
        self.0.back()
    }
}

/// Default `app.reload_min_interval_ms` (PLAN-F22-CONFIG.md 4.5): at most
/// one reload per this interval, whatever triggers it. `app.*` is not parsed
/// yet (`cfgld`/`cfgky`); this constant is the placeholder the HTTP route
/// throttles with until then (tracked in `docs/ROADMAP.md`, F22-CONFIG).
pub const DEFAULT_MIN_RELOAD_INTERVAL: Duration = Duration::from_millis(1000);

#[cfg(test)]
mod tests;
