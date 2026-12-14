//! The console's line: go2rtc's `HH:MM:SS.mmm LVL [module] message
//! key=value`, which openIVR parses (the level is the second word).
//!
//! The pure builders - one bounded line, no control character, a bounded
//! value - are `oxrtc_logsink::line`; this file reads a tracing event and
//! hands them what they need.

use std::fmt;

use oxrtc_logsink::Level;
use oxrtc_logsink::line::{self, MAX_FIELDS};
use tracing::field::{Field, Visit};
use tracing::{Event, Subscriber};
use tracing_log::NormalizeEvent;
use tracing_subscriber::fmt::format::Writer;
use tracing_subscriber::fmt::{FmtContext, FormatEvent, FormatFields};
use tracing_subscriber::registry::LookupSpan;

use super::modules::named;

/// An event's message and its other fields, in the order they were written.
#[derive(Default)]
pub(crate) struct Fields {
    pub(crate) message: String,
    pub(crate) rest: Vec<(&'static str, String)>,
}

impl Visit for Fields {
    fn record_str(&mut self, field: &Field, value: &str) {
        self.keep(field, value.to_owned());
    }

    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        self.keep(field, format!("{value:?}"));
    }
}

impl Fields {
    fn keep(&mut self, field: &Field, value: String) {
        let name = field.name();
        if name == "message" {
            self.message = value;
        } else if !name.starts_with("log.") && self.rest.len() < MAX_FIELDS {
            self.rest.push((name, value));
        }
    }
}

/// One log line, without its line break.
pub fn line(time: &str, level: Level, target: &str, message: &str, fields: &[(&str, String)]) -> String {
    let (module, message) = named(target, message);
    line::build(time, level, module, message, fields)
}

/// The event formatter.
#[derive(Debug, Clone, Copy, Default)]
pub struct Go2rtcFormat;

impl<S, N> FormatEvent<S, N> for Go2rtcFormat
where
    S: Subscriber + for<'a> LookupSpan<'a>,
    N: for<'a> FormatFields<'a> + 'static,
{
    fn format_event(&self, _ctx: &FmtContext<'_, S, N>, mut writer: Writer<'_>, event: &Event<'_>) -> fmt::Result {
        let normalized = event.normalized_metadata();
        let metadata = normalized.as_ref().unwrap_or_else(|| event.metadata());
        let mut fields = Fields::default();
        event.record(&mut fields);
        let time = crate::clock::now();
        writeln!(writer, "{}", line(&time, *metadata.level(), metadata.target(), &fields.message, &fields.rest))
    }
}
