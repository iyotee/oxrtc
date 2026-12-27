//! [`Engine`]: one reload attempt, start to report.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Instant, SystemTime};

use oxrtc_api::config::key_paths as plan;
use oxrtc_api::config::{Config, EffectiveView, Layer, LoadedTree, Tree, load_layers_tree};
use oxrtc_api::{ReloadFailure, ReloadReport, ReloadSourceStamp};
use oxrtc_core::spec::redact;

use super::{Change, Component, Refusal, Trigger};

/// What `failed.component` says when the candidate itself was refused.
pub const LOAD: &str = "load";

/// A file's modification time and size: what "the file changed" means for
/// `sources[].changed` (the content is compared by tree, not here).
type Stamp = (Option<SystemTime>, u64);

/// A registered component and what it last committed against.
struct Slot {
    component: Box<dyn Component>,
    /// The candidate this component last committed (or the configuration
    /// the server started from): [`Change::old`].
    applied: Arc<Config>,
    /// Its last commit was refused in whole or in part: asked again at the
    /// next reload whether or not the file moved.
    retry: bool,
}

/// The reload engine: the sources it reads, the components registered
/// against them, and what each last committed.
pub struct Engine {
    layers: Vec<Layer>,
    slots: Vec<Slot>,
    /// The tree of the last candidate accepted: what the next one is diffed
    /// against to find who is asked.
    loaded: Tree,
    /// The tree the process started with: what a key nothing applies live is
    /// compared with, so that it stays "pending restart" in every report
    /// until the file says what the running server says again.
    started: Tree,
    seed: Arc<Config>,
    stamps: HashMap<PathBuf, Stamp>,
    /// What `GET /api/config?effective` shows: replaced when a candidate is accepted.
    view: Option<EffectiveView>,
}

fn stamp(path: &std::path::Path) -> Stamp {
    match std::fs::metadata(path) {
        Ok(meta) => (meta.modified().ok(), meta.len()),
        Err(_) => (None, 0),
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

impl Engine {
    /// An engine for a server that started from `started`, read from
    /// `layers`. No component is registered: every change is "pending
    /// restart" until [`Engine::register`] is called.
    pub fn new(layers: Vec<Layer>, started: &LoadedTree) -> Self {
        let mut engine = Self {
            layers,
            slots: Vec::new(),
            loaded: started.tree.clone(),
            started: started.tree.clone(),
            seed: Arc::new(started.config.clone()),
            stamps: HashMap::new(),
            view: None,
        };
        engine.stamps = engine.current_stamps().into_iter().collect();
        engine
    }

    /// The cell the API's effective view reads: every accepted reload puts
    /// the new configuration in it.
    #[must_use]
    pub fn with_view(mut self, view: EffectiveView) -> Self {
        self.view = Some(view);
        self
    }

    /// Registers `component`, which starts from the configuration the server
    /// started with.
    pub fn register(&mut self, component: Box<dyn Component>) {
        self.slots.push(Slot { component, applied: self.seed.clone(), retry: false });
    }

    fn current_stamps(&self) -> Vec<(PathBuf, Stamp)> {
        self.layers
            .iter()
            .filter_map(|layer| match layer {
                Layer::File(path) => Some((path.clone(), stamp(path))),
                _ => None,
            })
            .collect()
    }

    /// The candidate, read and checked as a start checks it: anything a
    /// start would refuse refuses the reload, and nothing has changed.
    fn load(&self) -> Result<LoadedTree, String> {
        // A FIFO, a device or a directory is not read twice: opening a FIFO
        // with no writer would block the one task that runs every reload.
        for layer in &self.layers {
            if let Layer::File(path) = layer
                && std::fs::metadata(path).is_ok_and(|meta| !meta.is_file())
            {
                return Err(format!("{}: not a regular file, a reload reads it again", path.display()));
            }
        }
        let loaded = load_layers_tree(&self.layers).map_err(|e| redact(&e.to_string()))?;
        oxrtc_api::Auth::from_config(&loaded.config.api).map_err(|e| redact(&e.to_string()))?;
        crate::check::check_config(&loaded.config).map_err(|e| redact(&e))?;
        Ok(loaded)
    }

    /// One reload attempt. `check`: everything runs, nothing commits.
    /// Blocking (it reads files): call it off the runtime's workers.
    pub fn run(&mut self, trigger: Trigger, check: bool) -> ReloadReport {
        let start = Instant::now();
        let now = self.current_stamps();
        let sources: Vec<ReloadSourceStamp> = now
            .iter()
            .map(|(path, stamp)| ReloadSourceStamp {
                path: path.display().to_string(),
                changed: self.stamps.get(path) != Some(stamp),
            })
            .collect();
        let mut report = ReloadReport {
            at: unix_millis(),
            trigger: trigger.label().into(),
            check,
            ok: false,
            sources,
            ..ReloadReport::default()
        };
        let candidate = match self.load() {
            Ok(candidate) => candidate,
            Err(error) => {
                report.failed.push(ReloadFailure { component: LOAD.into(), keys: Vec::new(), error });
                report.pending_restart = self.pending(&self.loaded);
                report.elapsed_ms = elapsed_ms(start);
                return report;
            }
        };
        let effective = self.view.as_ref().filter(|_| !check).map(|_| candidate.effective());
        let changed = plan::diff(&self.loaded, &candidate.tree);
        let prefixes: Vec<&[&str]> = self.slots.iter().map(|slot| slot.component.prefixes()).collect();
        let mut grouped = plan::plan(&changed, &prefixes);
        let config = Arc::new(candidate.config);
        for (index, slot) in self.slots.iter_mut().enumerate() {
            let mut keys = grouped.groups.remove(&index).unwrap_or_default();
            if keys.is_empty() {
                if !slot.retry {
                    continue;
                }
                keys = slot.component.prefixes().iter().map(|p| (*p).to_owned()).collect();
            }
            let change = Change { keys: keys.clone(), old: slot.applied.clone(), new: config.clone() };
            let name = slot.component.name();
            let prepared = match slot.component.prepare(&change) {
                Ok(prepared) => prepared,
                Err(error) => {
                    slot.retry |= !check;
                    report.failed.push(ReloadFailure { component: name.into(), keys, error: redact(&error) });
                    continue;
                }
            };
            if check {
                report.applied.extend(keys);
                continue;
            }
            let done = prepared.commit();
            slot.applied = done.baseline.unwrap_or_else(|| config.clone());
            slot.retry = !done.refused.is_empty();
            keys.retain(|key| !done.refused.iter().any(|r| plan::under(key, &r.key)));
            report.applied.extend(keys);
            for Refusal { key, error } in done.refused {
                report.failed.push(ReloadFailure { component: name.into(), keys: vec![key], error: redact(&error) });
            }
        }
        report.applied.sort();
        report.pending_restart = self.pending(&candidate.tree);
        report.warnings = candidate.warnings;
        report.ok = report.failed.is_empty();
        if !check {
            if let (Some(view), Some(effective)) = (&self.view, effective) {
                view.set(effective);
            }
            self.loaded = candidate.tree;
            self.stamps = now.into_iter().collect();
        }
        report.elapsed_ms = elapsed_ms(start);
        report
    }

    /// The paths of `tree` that differ from what the process started with and
    /// that no component applies: they wait for a restart.
    fn pending(&self, tree: &Tree) -> Vec<String> {
        let prefixes: Vec<&[&str]> = self.slots.iter().map(|slot| slot.component.prefixes()).collect();
        plan::plan(&plan::diff(&self.started, tree), &prefixes).unclaimed
    }
}
