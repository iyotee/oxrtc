//! What a path change may not do, whatever its syntax (N-PATHS-REGEX PA2).
//!
//! Two rules sit between a change that parsed and a change that is kept:
//!
//! * the keys that run a command or write a file - the hooks (`runOn*`),
//!   `recordPath`, `alwaysAvailableFile`, `rpiCameraTuningFile` - and the
//!   `forward` destinations (which make the server connect somewhere) are
//!   the file's alone: a change through the API may keep them as they are and
//!   may not give them another value. MediaMTX 1.21.3 lets its API set every
//!   one (a `runOnInit` through `POST /v3/config/paths/add` runs a command as
//!   the server's user, measured); here the API's credential is not that
//!   power (D48's rule for `ffmpeg:` in `/api/config`, applied the same way);
//! * every source an entry gives passes the hub's own check, the one
//!   `PUT /api/streams` ends in: the scheme has a driver, the URL parses, no
//!   source is a command or a file, and a loop of aliases is refused. A
//!   pattern's source is checked with a sample name and sample captures, as
//!   the file's reading does.

use oxrtc_core::paths::{PathContext, PathPattern, Template};

use crate::ApiState;
use crate::config::{Family, NameKind, PATH_KEYS, PathPartial, PathValue, PathsSection, name_kind, path_effective};
use crate::paths_store::PathsFailure;

const SAMPLE_NAME: &str = "sample";
const SAMPLE_CAPTURE: &str = "sample";

/// Whether the API may not give `key` another value than the file's.
fn is_gated(family: Family, key: &str) -> bool {
    matches!(family, Family::Hooks | Family::Forward)
        || matches!(key, "recordPath" | "alwaysAvailableFile" | "rpiCameraTuningFile")
}

/// The first gated key `next` gives an entry (or the defaults) another value
/// than `previous` does, as `entry` or `pathDefaults`.
fn changed_gate(previous: (&PathPartial, &PathPartial), next: (&PathPartial, &PathPartial)) -> Option<&'static str> {
    PATH_KEYS
        .iter()
        .filter(|spec| is_gated(spec.family, spec.name))
        .find(|spec| path_effective(previous.0, previous.1, spec.name) != path_effective(next.0, next.1, spec.name))
        .map(|spec| spec.name)
}

fn gate(previous: &PathsSection, next: &PathsSection) -> Result<(), PathsFailure> {
    let none = PathPartial::default();
    if let Some(key) = changed_gate((&previous.defaults, &none), (&next.defaults, &none)) {
        return Err(refused(key, "pathDefaults"));
    }
    for (name, entry) in &next.entries {
        let before = previous.entries.iter().find(|(old, _)| old == name).map_or(&none, |(_, e)| e);
        if let Some(key) = changed_gate((&previous.defaults, before), (&next.defaults, entry)) {
            return Err(refused(key, "an entry"));
        }
    }
    Ok(())
}

fn refused(key: &str, where_: &str) -> PathsFailure {
    PathsFailure {
        status: 403,
        message: format!(
            "{key} of {where_} is the file's alone: a change through the API cannot give it another value (set it in the configuration file)"
        ),
    }
}

/// The sources an entry gives, `source` or `sources`, with the keywords
/// (`publisher`, `redirect`, `rpiCamera`) that stand for no URL left out.
fn sources_of(defaults: &PathPartial, entry: &PathPartial) -> Vec<String> {
    let list = match path_effective(defaults, entry, "sources") {
        PathValue::Strings(list) if !list.is_empty() => list,
        _ => match path_effective(defaults, entry, "source") {
            PathValue::Text(text) if !text.is_empty() => vec![text],
            _ => Vec::new(),
        },
    };
    list.into_iter().filter(|s| !matches!(s.as_str(), "publisher" | "redirect" | "rpiCamera")).collect()
}

fn check_sources(
    state: &ApiState,
    name: &str,
    defaults: &PathPartial,
    entry: &PathPartial,
) -> Result<(), PathsFailure> {
    let sources = sources_of(defaults, entry);
    if sources.is_empty() {
        return Ok(());
    }
    let (groups, sample) = match name_kind(name) {
        NameKind::Plain => (0, name),
        NameKind::Pattern => (PathPattern::parse(name).map_or(0, |p| p.groups()), SAMPLE_NAME),
        NameKind::AllOthers => (0, SAMPLE_NAME),
    };
    let context = PathContext::new(sample, vec![SAMPLE_CAPTURE.to_owned(); groups], "");
    let mut expanded = Vec::with_capacity(sources.len());
    for source in &sources {
        let template = Template::parse(source).map_err(|error| PathsFailure::bad(format!("source: {error}")))?;
        if template.highest_group() > groups {
            return Err(PathsFailure::bad(format!(
                "source: names group ${} and the key has {groups} capturing group{}",
                template.highest_group(),
                if groups == 1 { "" } else { "s" }
            )));
        }
        let text = template.expand(&context).map_err(|error| PathsFailure::bad(format!("source: {error}")))?;
        expanded.push(text);
    }
    let checked = if name_kind(name) == NameKind::Plain { name } else { SAMPLE_NAME };
    state
        .hub
        .check(checked, &expanded)
        .map_err(|error| PathsFailure::bad(format!("source: {}", oxrtc_core::spec::redact(&error.to_string()))))
}

/// The two rules over the change from `previous` to `next`.
///
/// # Errors
/// `403` for a gated key given another value, `400` for a source the hub
/// would refuse.
pub(crate) fn guard(state: &ApiState, previous: &PathsSection, next: &PathsSection) -> Result<(), PathsFailure> {
    gate(previous, next)?;
    let defaults_changed = previous.defaults != next.defaults;
    for (name, entry) in &next.entries {
        let same = previous.entries.iter().any(|(old, e)| old == name && e == entry);
        if same && !defaults_changed {
            continue;
        }
        check_sources(state, name, &next.defaults, entry)?;
    }
    Ok(())
}
