//! Where `streams:` and `paths:` meet (N-PATHS-REGEX PF2, plan 3.1).
//!
//! go2rtc's `streams:` is MediaMTX's `paths:` with the sources written as a
//! list, so one file may hold both. This module turns the two sections into
//! one [`Plan`]: the streams to create, the ones to hold from the start and
//! what this build reads but does not serve yet. It runs on every start, on a
//! reload candidate and under `--validate-conf` (through
//! [`crate::check::check_config`]): a source that cannot be built, a template
//! naming a group its pattern lacks, or a name given sources twice is refused
//! when the file is read, never at the first client.
//!
//! The rules (decision DA of the plan):
//! * a `streams:` name is literal; a `paths:` key starting with `~` is a
//!   pattern, and `all`, `all_others` and `~^.*$` are one alias;
//! * a `streams:` and a `paths:` entry of one literal name merge: the sources
//!   come from `streams:`, the settings from `paths:`; both giving a source is
//!   refused naming both;
//! * a `paths:` entry with MediaMTX's default `source: publisher` is a stream
//!   that waits for a publisher: no stream is made for it here;
//! * MediaMTX's `sourceOnDemand: no` means the source is pulled and held from
//!   the start; go2rtc's `streams:` entries stay on demand. The default of a
//!   `paths:` entry is MediaMTX's, the default of a `streams:` entry is
//!   go2rtc's, and a `sourceOnDemand` the file writes (in the entry, or in
//!   `pathDefaults:`) decides for both.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use oxrtc_api::config::{Config, NameKind, PathPartial, PathValue, name_kind, path_effective};
use oxrtc_core::paths::{PathContext, PathKey, PathTable, Template};
use oxrtc_core::spec::SourceSpec;

/// What a source template is expanded with to prove it builds.
const SAMPLE_CAPTURE: &str = "sample";
const SAMPLE_NAME: &str = "sample/name";
const SAMPLE_QUERY: &str = "a=b";

/// What the two sections ask of the hub.
#[derive(Debug, Default)]
pub struct Plan {
    /// Streams to create, in order: the file's `streams:` first, then the
    /// literal `paths:` entries that give sources.
    pub streams: Vec<(String, Vec<String>)>,
    /// Names of `streams` to hold from the start (`sourceOnDemand: no`).
    pub held: BTreeSet<String>,
    /// Entries of `paths:`.
    pub entries: usize,
    /// Of those, the ones that are a pattern or the `all_others` alias.
    pub patterns: usize,
    /// The two sections as the hub's path table (`Hub::set_paths`), which
    /// makes a pattern's stream when a client asks for a name it matches.
    pub table: Option<Arc<PathTable>>,
    /// What the file asks and this build does not serve yet, said once each.
    pub notes: Vec<String>,
}

/// The sources an entry gives itself: its `sources` list, else its own
/// `source` when that is a source (not MediaMTX's `publisher` default).
fn own_sources(entry: &PathPartial) -> Vec<String> {
    match entry.get("sources") {
        Some(PathValue::Strings(list)) if !list.is_empty() => return list.clone(),
        _ => {}
    }
    match entry.get("source") {
        Some(PathValue::Text(text)) if !text.is_empty() => vec![text.clone()],
        _ => Vec::new(),
    }
}

/// Whether a source value stands for no URL.
fn is_keyword(source: &str) -> bool {
    matches!(source, "publisher" | "redirect" | "rpiCamera")
}

/// A source of an entry expanded with a sample name: the template is valid,
/// it names only groups the key has, and the result is a source.
fn check_template(source: &str, groups: usize) -> Result<(), String> {
    let template = Template::parse(source).map_err(|error| error.to_string())?;
    if template.highest_group() > groups {
        return Err(format!(
            "names group ${} and the key has {groups} capturing group{}",
            template.highest_group(),
            if groups == 1 { "" } else { "s" }
        ));
    }
    let context = PathContext::new(SAMPLE_NAME, vec![SAMPLE_CAPTURE.to_owned(); groups], SAMPLE_QUERY);
    let expanded = template.expand(&context).map_err(|error| error.to_string())?;
    SourceSpec::parse(&expanded).map(|_| ()).map_err(|error| oxrtc_core::spec::redact(&error.to_string()))
}

/// Merges `streams:` and `paths:` of a configuration, or says why they cannot
/// be (the message names keys, never a value).
pub fn plan(config: &Config) -> Result<Plan, String> {
    let defaults = &config.paths.defaults;
    let mut plan = Plan { streams: config.streams.clone(), ..Plan::default() };
    let literal: BTreeSet<&str> = config.streams.iter().map(|(name, _)| name.as_str()).collect();
    let mut settings: BTreeMap<&str, &PathPartial> = BTreeMap::new();
    for (name, entry) in &config.paths.entries {
        plan.entries += 1;
        let key = PathKey::parse(name).map_err(|error| format!("paths.{name}: {error}"))?;
        let groups = match &key {
            PathKey::Pattern(pattern) => pattern.groups(),
            PathKey::Exact(_) | PathKey::AllOthers => 0,
        };
        let pattern = name_kind(name) != NameKind::Plain;
        if pattern {
            plan.patterns += 1;
        }
        let given = own_sources(entry);
        let sources = if given.is_empty() { default_source(entry, defaults) } else { given.clone() };
        for (index, source) in sources.iter().enumerate().filter(|(_, source)| !is_keyword(source)) {
            check_template(source, groups).map_err(|why| {
                let which = if sources.len() > 1 { format!("sources[{index}]") } else { "source".to_owned() };
                format!("paths.{name}.{which}: {why}")
            })?;
        }
        for keyword in sources.iter().filter(|source| matches!(source.as_str(), "rpiCamera" | "redirect")) {
            plan.notes.push(format!("paths.{name}.source: {keyword} is read and not served by this build yet"));
        }
        if pattern {
            continue;
        }
        settings.insert(name, entry);
        if literal.contains(name.as_str()) {
            // The stream keeps its own list; `paths:` adds its settings.
            if given.iter().any(|source| source != "publisher") {
                return Err(format!(
                    "streams.{name} and paths.{name} both give a source: write the sources in one of the two"
                ));
            }
        } else if !sources.is_empty() && !sources.iter().any(|source| is_keyword(source)) {
            plan.streams.push((name.clone(), sources));
        }
    }
    for (name, sources) in &plan.streams {
        let entry = settings.get(name.as_str());
        let written = entry
            .and_then(|entry| entry.get("sourceOnDemand"))
            .or_else(|| defaults.get("sourceOnDemand"))
            .and_then(PathValue::as_bool);
        // MediaMTX holds a `paths:` source from the start; go2rtc's `streams:`
        // wait for a reader: a `streams:` name keeps that, even with settings.
        let hold = written.map_or(entry.is_some() && !literal.contains(name.as_str()), |on_demand| !on_demand);
        if hold && !sources.is_empty() {
            plan.held.insert(name.clone());
        }
    }
    // The rules of a whole table (a pattern's source on demand, `$G` groups,
    // a capture in a source's host), in MediaMTX's words where they are its.
    let table = oxrtc_api::core_table(&config.paths).map_err(|why| format!("paths: {why}"))?;
    plan.table = Some(Arc::new(table));
    Ok(plan)
}

/// The source an entry has through its defaults, as a list of at most one.
fn default_source(entry: &PathPartial, defaults: &PathPartial) -> Vec<String> {
    match path_effective(defaults, entry, "sources") {
        PathValue::Strings(list) if !list.is_empty() => return list,
        _ => {}
    }
    match path_effective(defaults, entry, "source") {
        PathValue::Text(text) if !text.is_empty() => vec![text],
        _ => Vec::new(),
    }
}

#[cfg(test)]
#[path = "paths_tests.rs"]
mod tests;
