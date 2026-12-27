//! The file's `paths:` as the core's table (N-PATHS-REGEX PA3).
//!
//! The file is read into [`PathsSection`] (every key with the value as its
//! kind reads it, [`crate::config`]); the engine's own types are the core's
//! ([`oxrtc_core::paths::PathTable`]: the entry a name selects, its captures,
//! MediaMTX's order of patterns). This is the one conversion between them:
//! the typed fields of the core's partial come from the keys they name, every
//! other key becomes a slot of its family, and a text that may hold a
//! credential becomes a [`Secret`] so that nothing printed can show it.
//!
//! The dry run ([`crate::paths_resolve`]) asks the table what the hub will ask
//! it. The table is compiled once per version of the section and reused
//! ([`TableCache`]): a thousand patterns are not compiled for every question.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use oxrtc_core::paths::{
    Family as CoreFamily, FamilyValue, PathDefaults, PathPartial as CorePartial, PathTable, Secret, Slot,
};

use crate::config::{Family, Kind, PathPartial, PathValue, PathsSection, path_key};

/// The keys the core's partial holds as fields: every other key is a slot.
#[cfg(test)]
const TYPED: &[&str] = &[
    "source",
    "sources",
    "sourceRedirect",
    "sourceOnDemand",
    "sourceOnDemandStartTimeout",
    "sourceOnDemandCloseAfter",
    "maxReaders",
    "overridePublisher",
    "disablePublisherOverride",
    "fallback",
    "useAbsoluteTimestamp",
    "sourceFingerprint",
    "allowCaptureInHost",
    "captureHosts",
    "maxDynamic",
];

fn duration(nanos: i64) -> Duration {
    Duration::from_nanos(u64::try_from(nanos).unwrap_or(0))
}

fn secret(value: &PathValue) -> Option<Secret> {
    value.as_text().map(Secret::from)
}

fn count(value: &PathValue) -> Option<u32> {
    value.as_int().map(|n| u32::try_from(n.max(0)).unwrap_or(u32::MAX))
}

/// One value of the file as a slot's value. A text is a secret unless its key
/// says it is a name from a closed set or a plain duration: a hook's command
/// and a forward's URL carry credentials, and a slot is never printed.
fn family_value(value: &PathValue, plain: bool) -> FamilyValue {
    match value {
        PathValue::Bool(b) => FamilyValue::Bool(*b),
        PathValue::Int(n) => FamilyValue::Int(*n),
        PathValue::Float(bits) => FamilyValue::Float(*bits),
        PathValue::Text(text) if plain => FamilyValue::Text(text.clone()),
        PathValue::Text(text) => FamilyValue::Secret(Secret::from(text.as_str())),
        PathValue::Duration(nanos) => FamilyValue::Duration(*nanos),
        PathValue::Size(bytes) => FamilyValue::Size(*bytes),
        PathValue::Uints(list) => FamilyValue::Uints(list.clone()),
        PathValue::Floats(list) => FamilyValue::Floats(list.clone()),
        PathValue::Strings(list) => FamilyValue::Strings(list.clone()),
        PathValue::Records(rows) => FamilyValue::Records(
            rows.iter()
                .map(|row| row.iter().map(|(key, inner)| (key.clone(), family_value(inner, false))).collect())
                .collect(),
        ),
    }
}

fn core_family(family: Family) -> CoreFamily {
    match family {
        Family::General | Family::Redirect => CoreFamily::General,
        Family::AlwaysAvailable => CoreFamily::AlwaysAvailable,
        Family::Forward => CoreFamily::Forward,
        Family::Record => CoreFamily::Record,
        Family::Auth => CoreFamily::Auth,
        Family::Publisher => CoreFamily::Publisher,
        Family::RtspSource => CoreFamily::RtspSource,
        Family::MpegTs => CoreFamily::MpegTs,
        Family::Rtp => CoreFamily::Rtp,
        Family::Moq => CoreFamily::Moq,
        Family::Whep => CoreFamily::Whep,
        Family::RpiCamera => CoreFamily::RpiCamera,
        Family::Hooks => CoreFamily::Hooks,
        Family::Oxrtc => CoreFamily::Oxrtc,
    }
}

/// An entry of the file as the core's partial: only what the entry says.
pub(crate) fn core_partial(entry: &PathPartial) -> CorePartial {
    let mut out = CorePartial::default();
    for (key, value) in entry.iter() {
        match key {
            "source" => out.source = secret(value),
            "sources" => {
                if let PathValue::Strings(list) = value {
                    out.sources = Some(list.iter().map(|s| Secret::from(s.as_str())).collect());
                }
            }
            "sourceRedirect" => out.source_redirect = secret(value),
            "sourceOnDemand" => out.on_demand = value.as_bool(),
            "sourceOnDemandStartTimeout" => out.start_timeout = value.as_duration().map(duration),
            "sourceOnDemandCloseAfter" => out.close_after = value.as_duration().map(duration),
            "maxReaders" => out.max_readers = count(value),
            "overridePublisher" => out.override_publisher = value.as_bool(),
            "disablePublisherOverride" => {
                // The deprecated key says the opposite; the new key wins.
                if entry.get("overridePublisher").is_none() {
                    out.override_publisher = value.as_bool().map(|disabled| !disabled);
                }
            }
            "fallback" => out.fallback = secret(value),
            "useAbsoluteTimestamp" => out.use_absolute_timestamp = value.as_bool(),
            "sourceFingerprint" => out.source_fingerprint = secret(value),
            "allowCaptureInHost" => out.allow_capture_in_host = value.as_bool(),
            "captureHosts" => {
                if let PathValue::Strings(list) = value {
                    out.capture_hosts = Some(list.clone());
                }
            }
            "maxDynamic" => out.max_dynamic = count(value),
            other => {
                let Some(spec) = path_key(other) else { continue };
                let plain = matches!(spec.kind, Kind::Bool | Kind::Int | Kind::Uint | Kind::Enum(_) | Kind::Duration);
                out.slots.insert(other.to_owned(), Slot::new(core_family(spec.family), family_value(value, plain)));
            }
        }
    }
    out
}

/// Whether `key` is a field of the core's partial rather than a slot.
#[cfg(test)]
pub(crate) fn is_typed(key: &str) -> bool {
    TYPED.contains(&key)
}

/// The table of a section, or why the core refuses it (the message names keys
/// and never a value).
pub(crate) fn core_table(section: &PathsSection) -> Result<PathTable, String> {
    let defaults = PathDefaults::new(core_partial(&section.defaults));
    let entries: Vec<(String, CorePartial)> =
        section.entries.iter().map(|(name, entry)| (name.clone(), core_partial(entry))).collect();
    PathTable::build(&defaults, &entries).map_err(|error| error.to_string())
}

/// The table of the section last asked about: built again only when the
/// section changed.
#[derive(Default)]
pub(crate) struct TableCache {
    held: Mutex<Option<(PathsSection, Arc<PathTable>)>>,
}

impl std::fmt::Debug for TableCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TableCache")
    }
}

impl TableCache {
    /// The table of `section`.
    pub(crate) fn table(&self, section: &PathsSection) -> Result<Arc<PathTable>, String> {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((seen, table)) = held.as_ref()
            && seen == section
        {
            return Ok(Arc::clone(table));
        }
        let table = Arc::new(core_table(section)?);
        *held = Some((section.clone(), Arc::clone(&table)));
        Ok(table)
    }
}

#[cfg(test)]
#[path = "paths_table_tests.rs"]
mod tests;
