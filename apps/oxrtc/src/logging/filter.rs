//! What the log lets through: one level for the server and one for each
//! module that has its own, built from `log:` and swapped in while the
//! server runs (F22LG1).
//!
//! go2rtc's `log.hls: trace` shows the HLS module's trace lines and
//! nothing else at trace; MediaMTX has one level. [`Levels`] is go2rtc's
//! behaviour over [`super::modules`]'s table, and [`ModuleFilter`] is the
//! tracing layer that applies it to every event of every sink at once, so
//! the console, the file and the `GET /api/log` ring all see what passes
//! and nothing else (go2rtc's ring is fed after the level too).

use oxrtc_api::config::LogSection;
use tracing::subscriber::Interest;
use tracing::{Event, Level, Metadata, Subscriber};
use tracing_log::NormalizeEvent;
use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::layer::{Context, Layer};

use super::modules::{MODULES, module};

/// Dependencies whose debug output is a flood: capped at `info`, whatever
/// the level of the module they belong to.
const NOISY: &[&str] = &["str0m", "dimpl", "hyper", "hyper_util", "h2", "axum", "tower", "tower_http", "mio"];

/// The target `tracing-log` gives an event that came in through the `log`
/// crate: the real target is read from the event itself.
const BRIDGED: &str = "log";

/// `log.level` and the names of a module's level: go2rtc's `trace`,
/// `debug`, `info`, `warn`, `error` and `disabled`, MediaMTX's four, and
/// `warning`, `off` and `none` as before.
pub fn parse_level(text: &str) -> Option<LevelFilter> {
    Some(match text.trim().to_ascii_lowercase().as_str() {
        "trace" => LevelFilter::TRACE,
        "debug" => LevelFilter::DEBUG,
        "info" => LevelFilter::INFO,
        "warn" | "warning" => LevelFilter::WARN,
        "error" => LevelFilter::ERROR,
        "disabled" | "off" | "none" => LevelFilter::OFF,
        _ => return None,
    })
}

/// The levels in force: [`Levels::default`] is `info` everywhere.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Levels {
    default: LevelFilter,
    /// The modules that have a level of their own, `(module, level)`.
    modules: Vec<(&'static str, LevelFilter)>,
}

impl Default for Levels {
    fn default() -> Self {
        Self { default: LevelFilter::INFO, modules: Vec::new() }
    }
}

impl Levels {
    /// The levels of `section`, and what was wrong with it: an unknown
    /// level or an unknown module is said, never a failure (go2rtc warns and
    /// goes on with the global level).
    pub fn from_section(section: &LogSection) -> (Self, Vec<String>) {
        let mut said = Vec::new();
        let mut levels = Self::default();
        match parse_level(&section.level) {
            Some(level) => levels.default = level,
            None => said.push(format!("log.level {:?} is unknown; using info", shown(&section.level))),
        }
        for (name, text) in &section.modules {
            let Some(known) = MODULES.iter().find(|m| **m == name.as_str()) else {
                said.push(format!("log.{} is not a module: {}", shown(name), MODULES.join(", ")));
                continue;
            };
            match parse_level(text) {
                Some(level) => levels.modules.push((known, level)),
                None => said.push(format!("log.{known} {:?} is unknown; log.level applies to it", shown(text))),
            }
        }
        (levels, said)
    }

    /// The level of `module`: its own, else the server's.
    pub fn of(&self, module: &str) -> LevelFilter {
        self.modules.iter().find(|(m, _)| *m == module).map_or(self.default, |(_, level)| *level)
    }

    /// The most verbose level anything has: what the `log` crate's global
    /// maximum must be so that a `log` record of any module can reach the
    /// filter.
    pub fn most_verbose(&self) -> LevelFilter {
        self.modules.iter().map(|(_, level)| *level).fold(self.default, LevelFilter::max)
    }

    /// Whether an event of `target` at `level` is written: the level of its
    /// module, the noisy dependencies capped at `info`.
    pub fn allows(&self, target: &str, level: &Level) -> bool {
        let wanted = self.of(module(target));
        let cap = if noisy(target) { wanted.min(LevelFilter::INFO) } else { wanted };
        level <= &cap
    }
}

/// A name from a file: at most 32 characters of it.
fn shown(text: &str) -> String {
    text.chars().take(32).collect()
}

fn noisy(target: &str) -> bool {
    let krate = target.split("::").next().unwrap_or(target);
    NOISY.contains(&krate)
}

/// Whether the module filter lets `metadata` through: a `log` record (decided
/// event by event), a span of the profiler (decided by the profiler's own
/// filter, per capture: refusing it here would disable it for good), or what
/// the levels allow.
fn passes(metadata: &Metadata<'_>, levels: &Levels) -> bool {
    metadata.target() == BRIDGED
        || metadata.target() == oxrtc_core::prof::PROF_TARGET
        || levels.allows(metadata.target(), metadata.level())
}

/// The layer that holds the [`Levels`]; replaced as a whole through the
/// reload handle when the section changes.
#[derive(Debug, Clone)]
pub struct ModuleFilter {
    levels: Levels,
}

impl ModuleFilter {
    /// A layer that applies `levels`.
    pub fn new(levels: Levels) -> Self {
        Self { levels }
    }
}

impl<S: Subscriber> Layer<S> for ModuleFilter {
    fn register_callsite(&self, metadata: &'static Metadata<'static>) -> Interest {
        // A `log` record is decided by its own target, event by event.
        if passes(metadata, &self.levels) { Interest::always() } else { Interest::never() }
    }

    fn enabled(&self, metadata: &Metadata<'_>, _ctx: Context<'_, S>) -> bool {
        passes(metadata, &self.levels)
    }

    fn event_enabled(&self, event: &Event<'_>, _ctx: Context<'_, S>) -> bool {
        match event.normalized_metadata() {
            Some(real) => self.levels.allows(real.target(), real.level()),
            None => true,
        }
    }
}
