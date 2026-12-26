//! Recording as the server runs it: the `record:` section becomes a
//! [`oxrtc_record::Manager`] writing files (F19). The engine is
//! `crates/record`; this is only what the binary decides: when it runs, in
//! which time zone the segments are named, what is said at start.

use std::sync::Arc;

use oxrtc_api::config::Config;
use oxrtc_core::Hub;
use oxrtc_record::{Events, FileSinks, Manager};

/// The recorders of a running server.
pub struct Recording {
    /// Keeps the recorders matched to the hub's streams.
    pub manager: Arc<Manager>,
    /// What the recorders announce: a segment made, a segment complete.
    pub events: Events,
}

/// Starts recording the streams `record:` selects, or nothing when the section
/// is not enabled (no task, no timer: a server that records nothing pays
/// nothing for the feature). Must be called within a tokio runtime.
pub fn start(config: &Config, hub: &Arc<Hub>) -> Result<Option<Recording>, crate::app::StartError> {
    if !config.record.enabled {
        return Ok(None);
    }
    // A template that cannot name a segment is refused here, before anything
    // runs, naming the key; the registry's sample of a text key cannot be a
    // template, so the configuration's own reading leaves it to this.
    oxrtc_record::check_path(&config.record.settings.path)
        .map_err(|why| crate::app::StartError::Config(format!("record.path: {why}")))?;
    if let Some(warning) = oxrtc_record::path_warning(&config.record.settings.path) {
        tracing::warn!("record: {warning}");
    }
    let events = Events::default();
    // The segments' local time is the system's; `%z` and `%s` name the instant
    // whatever it is, and a server whose zone cannot be read names them in UTC.
    let zone = jiff::tz::TimeZone::try_system().unwrap_or(jiff::tz::TimeZone::UTC);
    let sinks = FileSinks::new(events.clone(), zone);
    let manager = Manager::new(config.record.clone(), Arc::new(sinks));
    manager.start(hub);
    tracing::info!(
        path = %config.record.settings.path,
        format = config.record.settings.format.as_str(),
        segment_seconds = config.record.settings.segment.as_secs(),
        part_ms = u64::try_from(config.record.settings.part.as_millis()).unwrap_or(u64::MAX),
        io_threads = oxrtc_record::io_threads(),
        "record: recording"
    );
    Ok(Some(Recording { manager, events }))
}
