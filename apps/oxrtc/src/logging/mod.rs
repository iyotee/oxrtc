//! Logs on stdout in go2rtc's shape, which openIVR parses (the level is the
//! second word): `HH:MM:SS.mmm LVL [module] message key=value`.
//!
//! | File | What it holds |
//! |---|---|
//! | `modules.rs` | THE module table: the names `log.<module>` takes and the targets each owns |
//! | `filter.rs` | the levels (`log.level`, `log.<module>`) and the layer that applies them live |
//! | `layer.rs` | the console's line, built from a tracing event, in the layout in force |
//! | `style.rs` | `log.format` and `log.time`: the layout and the time, applied live |
//! | `sinks.rs` | `log.output` / `log.destinations`: the sinks in force, each with its own queue and thread |
//! | `writer.rs` | the bounded, lossy queue to one sink |
//! | `memory.rs` | the ring `GET /api/log` answers |
//!
//! The `log` crate (retina's) is bridged into `tracing`, and retina's warnings
//! are demoted to debug: with cheap cameras they are routine ("unexpected RTSP
//! message", "late packet") and would drown the operator's log.

use oxrtc_api::config::LogSection;
use oxrtc_rtsp_client::RETINA_LOG_TARGET;
use tracing::Level;
use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::layer::{Layer as _, SubscriberExt};
use tracing_subscriber::{Registry, reload};

pub mod filter;
pub mod layer;
pub mod memory;
pub mod modules;
pub mod sinks;
pub mod style;
pub mod writer;

pub(crate) use layer::Fields;
pub use layer::{ConsoleFormat, line};
pub use modules::{module, named};
pub use oxrtc_logsink::line::level_word;

use std::sync::Arc;

use filter::{Levels, ModuleFilter};
use oxrtc_logsink::sink::Plain;
use sinks::{Fanout, SinkSet};
use style::{Style, Terminal, choose};

/// The `log` crate's bridge into `tracing`, demoting retina's warnings.
#[derive(Debug, Clone, Copy, Default)]
pub struct Bridge;

/// The level a `log` record is shown at.
pub fn bridged_level(target: &str, level: log::Level) -> log::Level {
    let retina = target == RETINA_LOG_TARGET || target.starts_with("retina::");
    if retina && level == log::Level::Warn { log::Level::Debug } else { level }
}

impl log::Log for Bridge {
    fn enabled(&self, _metadata: &log::Metadata<'_>) -> bool {
        // The tracing filter decides; `log::set_max_level` skips the rest early.
        true
    }

    fn log(&self, record: &log::Record<'_>) {
        let level = bridged_level(record.target(), record.level());
        let demoted = log::Record::builder()
            .args(*record.args())
            .level(level)
            .target(record.target())
            .module_path(record.module_path())
            .file(record.file())
            .line(record.line())
            .build();
        let _ = tracing_log::format_trace(&demoted);
    }

    fn flush(&self) {}
}

fn log_max(level: LevelFilter) -> log::LevelFilter {
    match level.into_level() {
        None => log::LevelFilter::Off,
        Some(Level::ERROR) => log::LevelFilter::Error,
        // A retina warning shown at debug must still reach the bridge.
        Some(Level::WARN) => log::LevelFilter::Warn,
        Some(Level::INFO) => log::LevelFilter::Info,
        Some(Level::DEBUG) => log::LevelFilter::Debug,
        Some(Level::TRACE) => log::LevelFilter::Trace,
    }
}

/// Changes the levels, the layout and the sinks of the installed logger.
pub struct LogHandle {
    reload: reload::Handle<ModuleFilter, Registry>,
    /// The layout and the time of the lines.
    style: Arc<Style>,
    /// What the empty `log.format` is decided from.
    terminal: Terminal,
    /// Where the lines go: written out when the handle is dropped, at exit.
    sinks: Arc<SinkSet>,
    /// The lines `GET /api/log` answers.
    memory: Arc<oxrtc_api::LogRing>,
}

impl std::fmt::Debug for LogHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LogHandle")
    }
}

impl Drop for LogHandle {
    fn drop(&mut self) {
        // What the last error before exit 1 queued must reach its reader.
        self.sinks.shutdown();
    }
}

impl LogHandle {
    /// The lines kept in memory for `GET /api/log` (go2rtc's 1 MiB).
    pub fn memory(&self) -> Arc<oxrtc_api::LogRing> {
        self.memory.clone()
    }

    /// Applies `log:` while the server runs: the levels, then `log.format`
    /// and `log.time`, then the destinations. An unknown level, module,
    /// format, time or destination is said in the log and returned, never a
    /// failure; a file that cannot be opened keeps the sinks as they were.
    pub fn apply(&self, section: &LogSection) -> Vec<String> {
        self.applier().apply(section)
    }

    /// [`LogApplier::prepare`].
    pub fn prepare(&self, section: &LogSection) -> Result<LogPrepared, String> {
        self.applier().prepare(section)
    }

    /// A handle that applies `log:` from elsewhere (the reload engine's
    /// `log` component keeps one for the life of the server).
    pub fn applier(&self) -> LogApplier {
        LogApplier {
            reload: self.reload.clone(),
            style: self.style.clone(),
            terminal: self.terminal,
            sinks: self.sinks.clone(),
        }
    }

    /// A handle that asks the file sinks to open their files again, for
    /// `SIGUSR1` and the log API.
    pub fn reopener(&self) -> Reopener {
        Reopener(self.sinks.clone())
    }
}

/// Reopens the log files: what `logrotate`'s `postrotate` asks after it
/// renamed one.
#[derive(Clone)]
pub struct Reopener(Arc<SinkSet>);

impl Reopener {
    /// Asks every sink to reopen its file; how many were asked.
    pub fn reopen(&self) -> usize {
        self.0.reopen()
    }
}

/// What changes the installed logger: [`LogHandle::apply`] on its own,
/// cloneable and `'static`.
#[derive(Clone)]
pub struct LogApplier {
    reload: reload::Handle<ModuleFilter, Registry>,
    style: Arc<Style>,
    terminal: Terminal,
    sinks: Arc<SinkSet>,
}

/// A `log:` section whose sinks are opened and which nothing yet uses.
pub struct LogPrepared {
    applier: LogApplier,
    section: LogSection,
    planned: sinks::Planned,
}

impl LogPrepared {
    /// Puts it in force; what [`check`] says is said in the log and returned.
    pub fn commit(self) -> Vec<String> {
        self.applier.sinks.commit(self.planned);
        self.applier.apply_levels(&self.section)
    }
}

impl LogApplier {
    /// Opens the sinks `section` asks for without changing anything: a file
    /// that cannot be opened is an error that names it, and the start or the
    /// reload that asked is refused with what ran before still running.
    pub fn prepare(&self, section: &LogSection) -> Result<LogPrepared, String> {
        let (wanted, _) = sinks::destinations(section);
        let planned = self.sinks.plan(&wanted, &self.style)?;
        Ok(LogPrepared { applier: self.clone(), section: section.clone(), planned })
    }

    /// Applies `log:`; a sink that cannot be opened is said (an error in the
    /// log, the old sinks kept) and the rest still applies.
    pub fn apply(&self, section: &LogSection) -> Vec<String> {
        match self.prepare(section) {
            Ok(prepared) => prepared.commit(),
            Err(error) => {
                let mut said = self.apply_levels(section);
                tracing::error!("{error}");
                said.push(error);
                said
            }
        }
    }

    fn apply_levels(&self, section: &LogSection) -> Vec<String> {
        let (levels, mut said) = Levels::from_section(section);
        let (layout, time, style_said) = choose(section, self.terminal);
        said.extend(style_said);
        said.extend(sinks::destinations(section).1);
        let named = oxrtc_logsink::format::Format::parse(&section.format).is_some();
        self.style.set(layout, time, !named);
        let most_verbose = levels.most_verbose();
        if let Err(error) = self.reload.reload(ModuleFilter::new(levels)) {
            tracing::warn!("cannot change the log levels: {error}");
        }
        log::set_max_level(log_max(most_verbose));
        for line in &said {
            tracing::warn!("{line}");
        }
        said
    }
}

/// What `section` has that [`LogHandle::apply`] would only warn about (an
/// unknown level, module, format, time or destination), without applying
/// anything: a reload refuses such a file where a start warns and goes on.
pub fn check(section: &LogSection) -> Vec<String> {
    let mut said = Levels::from_section(section).1;
    said.extend(choose(section, Terminal::default()).2);
    said.extend(sinks::destinations(section).1);
    said
}

/// Installs the logger at `info` (until [`LogHandle::apply`]). Fails if a
/// logger is already installed.
pub fn init() -> Result<LogHandle, String> {
    init_with(Box::new(|| Ok(Box::new(Plain(std::io::stdout())))), Terminal::detect())
}

/// [`init`], with the lines of the `stdout` destination written to what
/// `standard` opens (a file: the Windows service, which has no console). It is
/// asked again when a reload brings `stdout` back after leaving it.
pub fn init_to(standard: Box<sinks::Standard>) -> Result<LogHandle, String> {
    init_with(standard, Terminal::default())
}

fn init_with(standard: Box<sinks::Standard>, terminal: Terminal) -> Result<LogHandle, String> {
    let (subscriber, handle) = build(standard, terminal)?;
    tracing::subscriber::set_global_default(subscriber).map_err(|e| e.to_string())?;
    log::set_boxed_logger(Box::new(Bridge)).map_err(|e| e.to_string())?;
    log::set_max_level(log_max(LevelFilter::INFO));
    Ok(handle)
}

/// The subscriber and the handle that changes it. Three layers read events
/// and one reads spans: the module filter (global: it vetoes what the log's
/// levels refuse and lets the profiler's spans through, which the profiler's
/// own filter then decides), the console's format and the log ring, each
/// behind a per-layer filter that keeps the profiler's spans out of them (a
/// capture must not make them format a span nobody reads), and the profiler's
/// layer (F21D2, D152). While no capture runs every per-layer filter answers
/// "never" to a profiler's span: a span of a hot path is `tracing`'s cached
/// disabled-callsite check, as F21D1 measured it.
fn build(
    standard: Box<sinks::Standard>,
    terminal: Terminal,
) -> Result<(impl tracing::Subscriber + Send + Sync + 'static, LogHandle), String> {
    let style = Arc::new(Style::default());
    let (filter, reload) = reload::Layer::new(ModuleFilter::new(Levels::default()));
    // Never on the sink directly: a slow reader of a pipe would block the
    // runtime's workers (writer.rs).
    let sinks = SinkSet::new(standard, terminal, &style).map_err(|e| format!("cannot start the log writer: {e}"))?;
    let format =
        tracing_subscriber::fmt::layer().event_format(ConsoleFormat(style.clone())).with_writer(Fanout(sinks.clone()));
    let memory = Arc::new(oxrtc_api::LogRing::default());
    let kept = memory::MemoryLayer::new(memory.clone());
    let not_profiled = || tracing_subscriber::filter::filter_fn(|m| m.target() != oxrtc_core::prof::PROF_TARGET);
    let subscriber = tracing_subscriber::registry()
        .with(filter)
        .with(format.with_filter(not_profiled()))
        .with(kept.with_filter(not_profiled()))
        .with(oxrtc_diag::layer());
    Ok((subscriber, LogHandle { reload, style, terminal, sinks, memory }))
}

#[cfg(test)]
mod tests;
