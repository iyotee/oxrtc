//! Logs on stdout in go2rtc's shape, which openIVR parses (the level is the
//! second word): `HH:MM:SS.mmm LVL [module] message key=value`.
//!
//! | File | What it holds |
//! |---|---|
//! | `modules.rs` | THE module table: the names `log.<module>` takes and the targets each owns |
//! | `filter.rs` | the levels (`log.level`, `log.<module>`) and the layer that applies them live |
//! | `layer.rs` | the console's line, built from a tracing event |
//! | `writer.rs` | the bounded, lossy queue to the sink |
//! | `memory.rs` | the ring `GET /api/log` answers |
//! | `file.rs` | the rotating file of the Windows service |
//!
//! The `log` crate (retina's) is bridged into `tracing`, and retina's warnings
//! are demoted to debug: with cheap cameras they are routine ("unexpected RTSP
//! message", "late packet") and would drown the operator's log.

use oxrtc_api::config::LogSection;
use oxrtc_rtsp_client::RETINA_LOG_TARGET;
use tracing::Level;
use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::{Registry, reload};

pub mod file;
pub mod filter;
pub mod layer;
pub mod memory;
pub mod modules;
pub mod writer;

pub(crate) use layer::Fields;
pub use layer::{Go2rtcFormat, line};
pub use modules::{module, named};
pub use oxrtc_logsink::line::level_word;

use filter::{Levels, ModuleFilter};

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

/// Changes the levels of the installed logger.
pub struct LogHandle {
    reload: reload::Handle<ModuleFilter, Registry>,
    /// Writes out the queued lines when the handle is dropped, at exit.
    _flush: writer::LogFlush,
    /// The lines `GET /api/log` answers.
    memory: std::sync::Arc<oxrtc_api::LogRing>,
}

impl std::fmt::Debug for LogHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LogHandle")
    }
}

impl LogHandle {
    /// The lines kept in memory for `GET /api/log` (go2rtc's 1 MiB).
    pub fn memory(&self) -> std::sync::Arc<oxrtc_api::LogRing> {
        self.memory.clone()
    }

    /// Applies `log:` while the server runs: `log.level` for every module
    /// that has no entry, `log.<module>` for those that do. An unknown level
    /// or module is said in the log and returned, never a failure.
    pub fn apply(&self, section: &LogSection) -> Vec<String> {
        self.applier().apply(section)
    }

    /// A handle that applies `log:` from elsewhere (the reload engine's
    /// `log` component keeps one for the life of the server).
    pub fn applier(&self) -> LogApplier {
        LogApplier { reload: self.reload.clone() }
    }
}

/// What changes the installed logger's levels: [`LogHandle::apply`] on its
/// own, cloneable and `'static`.
#[derive(Clone)]
pub struct LogApplier {
    reload: reload::Handle<ModuleFilter, Registry>,
}

impl LogApplier {
    /// Applies `log:`; what [`check`] says is said in the log and returned.
    pub fn apply(&self, section: &LogSection) -> Vec<String> {
        let (levels, said) = Levels::from_section(section);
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
/// unknown level or module), without applying anything: a reload refuses
/// such a file where a start warns and goes on.
pub fn check(section: &LogSection) -> Vec<String> {
    Levels::from_section(section).1
}

/// Installs the logger at `info` (until [`LogHandle::apply`]). Fails if a
/// logger is already installed.
pub fn init() -> Result<LogHandle, String> {
    init_to(Box::new(std::io::stdout()))
}

/// [`init`], with the lines written to `sink` (a file: the Windows service).
pub fn init_to(sink: Box<dyn std::io::Write + Send>) -> Result<LogHandle, String> {
    let (filter, reload) = reload::Layer::new(ModuleFilter::new(Levels::default()));
    // Never on the sink directly: a slow reader of a pipe would block the
    // runtime's workers (writer.rs).
    let (writer, flush) =
        writer::spawn(sink, writer::QUEUE_LINES).map_err(|e| format!("cannot start the log writer: {e}"))?;
    let format = tracing_subscriber::fmt::layer().event_format(Go2rtcFormat).with_writer(writer);
    let memory = std::sync::Arc::new(oxrtc_api::LogRing::default());
    let kept = memory::MemoryLayer::new(memory.clone());
    let subscriber = tracing_subscriber::registry().with(filter).with(format).with(kept);
    tracing::subscriber::set_global_default(subscriber).map_err(|e| e.to_string())?;
    log::set_boxed_logger(Box::new(Bridge)).map_err(|e| e.to_string())?;
    log::set_max_level(log_max(LevelFilter::INFO));
    Ok(LogHandle { reload, _flush: flush, memory })
}

#[cfg(test)]
mod tests;
