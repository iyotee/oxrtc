//! `PathConf`: the settings of one path entry, typed (plan 3.1, PC2).
//!
//! An entry in a file is a [`PathPartial`] (every field optional: what the
//! entry says); [`PathDefaults`] is what every entry starts from;
//! [`PathConf::new`] merges the two the way MediaMTX's `newPath` does (the
//! partial wins field by field, a list replaces the whole list) and checks
//! everything that needs no other entry: the sources are templates that
//! expand into sources the server can read, a capture in the host of a
//! source is refused unless the entry allows it, the bounds hold. Which key
//! an entry sits under (a regular expression or a name) is the table's
//! business ([`super::PathTable`]).
//!
//! Nothing here prints a value: an error names a rule, a `Debug` shows a
//! secret as `<redacted>`.

use std::collections::BTreeMap;
use std::time::Duration;

use super::capture::{CaptureHostError, CaptureHosts, MAX_CAPTURE_HOSTS};
use super::family::{Family, FamilyValue, Secret, Slot};
use super::template::{PathContext, Template, TemplateError};
use super::validate_client_path;
use crate::spec::SourceSpec;

/// Most sources one entry lists (`sources:`).
pub const MAX_SOURCES: usize = 8;
/// Most keys one entry keeps in its family slots.
pub const MAX_SLOTS: usize = 256;
/// Most values (list items, records) one entry keeps in its family slots.
pub const MAX_SLOT_WEIGHT: usize = 4096;
/// Longest `sourceOnDemandStartTimeout` and `sourceOnDemandCloseAfter`.
pub const MAX_DELAY: Duration = Duration::from_secs(366 * 24 * 3600);

/// MediaMTX's `sourceOnDemandStartTimeout` and `sourceOnDemandCloseAfter`.
const DEFAULT_DELAY: Duration = Duration::from_secs(10);
const PUBLISHER: &str = "publisher";
const REDIRECT: &str = "redirect";

/// Why an entry was refused. The words are MediaMTX's where its rule is the
/// same (plan M2); none holds a source, a name or a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ConfError {
    /// `source` and `sources` both given.
    #[error("'source' and 'sources' cannot be used together")]
    SourcesAndSource,
    /// More than [`MAX_SOURCES`].
    #[error("'sources' lists at most {MAX_SOURCES} sources")]
    TooManySources,
    /// A source with no text.
    #[error("a source cannot be empty")]
    EmptySource,
    /// A source whose placeholders are not allowed.
    #[error("source {index}: {error}")]
    Template {
        /// Position in the list, from 1.
        index: usize,
        /// The refusal.
        error: TemplateError,
    },
    /// A source that, with every placeholder filled, is not a source the
    /// server can read.
    #[error("source {index} is not a valid source")]
    Source {
        /// Position in the list, from 1.
        index: usize,
    },
    /// `source: redirect` with no `sourceRedirect`.
    /// A reader's query would become part of an FFmpeg input.
    #[error("source {index}: $MTX_QUERY is not accepted in an ffmpeg: source")]
    QueryInFfmpeg {
        /// Position of the source.
        index: usize,
    },
    /// `source: redirect` with no target.
    #[error("source redirect must be filled")]
    RedirectMissing,
    /// `sourceRedirect` with another source.
    #[error("'sourceRedirect' is useless when source is not 'redirect'")]
    RedirectUseless,
    /// A redirect that is not `/name` or an RTSP URL.
    #[error("'sourceRedirect' is not a valid RTSP URL or path")]
    RedirectInvalid,
    /// A capture or `$MTX_PATH` in the host of a source.
    #[error(
        "source {index} puts a capture in its host: a client would choose the machine the server connects to (set 'allowCaptureInHost' and 'captureHosts' to allow it)"
    )]
    CaptureInHost {
        /// Position in the list, from 1.
        index: usize,
    },
    /// `allowCaptureInHost` with a source that needs `captureHosts` and none.
    #[error("'allowCaptureInHost' needs 'captureHosts' to name the machines a source may connect to")]
    CaptureHostsMissing,
    /// `captureHosts` without `allowCaptureInHost`.
    #[error("'captureHosts' is useless when 'allowCaptureInHost' is not set")]
    CaptureHostsUseless,
    /// An item of `captureHosts`.
    #[error("'captureHosts': {0}")]
    CaptureHost(CaptureHostError),
    /// More than [`MAX_CAPTURE_HOSTS`].
    #[error("'captureHosts' lists at most {MAX_CAPTURE_HOSTS} hosts")]
    TooManyCaptureHosts,
    /// A delay over [`MAX_DELAY`].
    #[error("a delay is at most 366 days")]
    DelayTooLong,
    /// More than [`MAX_SLOTS`] family keys.
    #[error("an entry holds at most {MAX_SLOTS} keys of the other families")]
    TooManySlots,
    /// More than [`MAX_SLOT_WEIGHT`] values in the family keys.
    #[error("the family keys of an entry hold at most {MAX_SLOT_WEIGHT} values")]
    SlotsTooBig,
}

/// Where a path's stream comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceKind {
    /// A client publishes to it (MediaMTX's `source: publisher`, its default).
    Publisher,
    /// The server pulls it: one source (`source:`) or several (`sources:`,
    /// oxrtc's), tried by what the reader can take.
    Sources(Vec<Template>),
    /// `source: redirect`: a reader is sent to the target, `/name` or an RTSP URL.
    Redirect(Secret),
}

/// What an entry says. Every field is optional: a field that is `None`
/// leaves the defaults' value.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PathPartial {
    /// `source`: `publisher`, `redirect` or a source with placeholders.
    pub source: Option<Secret>,
    /// `sources`: a list of sources (oxrtc's).
    pub sources: Option<Vec<Secret>>,
    /// `sourceRedirect`.
    pub source_redirect: Option<Secret>,
    /// `sourceOnDemand`; unset leaves the way of the file's section to decide.
    pub on_demand: Option<bool>,
    /// `sourceOnDemandStartTimeout`.
    pub start_timeout: Option<Duration>,
    /// `sourceOnDemandCloseAfter`.
    pub close_after: Option<Duration>,
    /// `maxReaders`; 0 is no limit.
    pub max_readers: Option<u32>,
    /// `overridePublisher`.
    pub override_publisher: Option<bool>,
    /// `fallback` (deprecated in MediaMTX): a path or an RTSP URL.
    pub fallback: Option<Secret>,
    /// `useAbsoluteTimestamp`.
    pub use_absolute_timestamp: Option<bool>,
    /// `sourceFingerprint`.
    pub source_fingerprint: Option<Secret>,
    /// `allowCaptureInHost` (oxrtc's, plan 3.4).
    pub allow_capture_in_host: Option<bool>,
    /// `captureHosts` (oxrtc's, plan 3.4).
    pub capture_hosts: Option<Vec<String>>,
    /// `maxDynamic` (oxrtc's, plan 3.5): the most dynamic streams of this
    /// entry; 0 is the hub's cap alone.
    pub max_dynamic: Option<u32>,
    /// The keys of the other families, by their key.
    pub slots: BTreeMap<String, Slot>,
}

impl PathPartial {
    /// `self` over `base`: a field `self` gives replaces `base`'s (a list
    /// replaces the list); a slot key of `self` replaces the same key.
    #[must_use]
    pub fn over(&self, base: &Self) -> Self {
        fn pick<T: Clone>(first: &Option<T>, second: &Option<T>) -> Option<T> {
            first.clone().or_else(|| second.clone())
        }
        let mut slots = base.slots.clone();
        slots.extend(self.slots.iter().map(|(key, slot)| (key.clone(), slot.clone())));
        Self {
            source: pick(&self.source, &base.source),
            sources: pick(&self.sources, &base.sources),
            source_redirect: pick(&self.source_redirect, &base.source_redirect),
            on_demand: pick(&self.on_demand, &base.on_demand),
            start_timeout: pick(&self.start_timeout, &base.start_timeout),
            close_after: pick(&self.close_after, &base.close_after),
            max_readers: pick(&self.max_readers, &base.max_readers),
            override_publisher: pick(&self.override_publisher, &base.override_publisher),
            fallback: pick(&self.fallback, &base.fallback),
            use_absolute_timestamp: pick(&self.use_absolute_timestamp, &base.use_absolute_timestamp),
            source_fingerprint: pick(&self.source_fingerprint, &base.source_fingerprint),
            allow_capture_in_host: pick(&self.allow_capture_in_host, &base.allow_capture_in_host),
            capture_hosts: pick(&self.capture_hosts, &base.capture_hosts),
            max_dynamic: pick(&self.max_dynamic, &base.max_dynamic),
            slots,
        }
    }
}

/// What every entry starts from (`pathDefaults:`). A field it leaves unset
/// has MediaMTX's default: `source: publisher`, a 10 s start timeout and
/// close-after, no reader limit, `overridePublisher: yes`, nothing else.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PathDefaults {
    values: PathPartial,
}

impl PathDefaults {
    /// Defaults that say `values`.
    pub fn new(values: PathPartial) -> Self {
        Self { values }
    }

    /// What the defaults say.
    pub fn values(&self) -> &PathPartial {
        &self.values
    }

    /// The configuration of a name no entry covers.
    pub fn conf(&self) -> Result<PathConf, ConfError> {
        PathConf::resolve(&self.values)
    }
}

/// The settings of one entry, merged with the defaults and checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathConf {
    /// Where the stream comes from.
    pub source: SourceKind,
    /// `sourceOnDemand`: `Some(true)`, `Some(false)`, or unset.
    pub on_demand: Option<bool>,
    /// How long a reader waits for the source.
    pub start_timeout: Duration,
    /// How long the source stays after the last reader.
    pub close_after: Duration,
    /// `maxReaders`; 0 is no limit.
    pub max_readers: u32,
    /// Whether a new publisher replaces the one there.
    pub override_publisher: bool,
    /// `fallback`.
    pub fallback: Option<Secret>,
    /// `useAbsoluteTimestamp`.
    pub use_absolute_timestamp: bool,
    /// `sourceFingerprint`.
    pub source_fingerprint: Secret,
    /// `allowCaptureInHost`.
    pub allow_capture_in_host: bool,
    /// `captureHosts`.
    pub capture_hosts: CaptureHosts,
    /// `maxDynamic`; 0 leaves the hub's own cap.
    pub max_dynamic: u32,
    slots: BTreeMap<String, Slot>,
}

impl PathConf {
    /// The entry `partial` says, over `defaults`: MediaMTX's `newPath`.
    pub fn new(defaults: &PathDefaults, partial: &PathPartial) -> Result<Self, ConfError> {
        Self::resolve(&partial.over(&defaults.values))
    }

    fn resolve(merged: &PathPartial) -> Result<Self, ConfError> {
        let delay = |value: Option<Duration>| {
            let value = value.unwrap_or(DEFAULT_DELAY);
            if value > MAX_DELAY { Err(ConfError::DelayTooLong) } else { Ok(value) }
        };
        let allow = merged.allow_capture_in_host.unwrap_or(false);
        let hosts = merged.capture_hosts.clone().unwrap_or_default();
        if hosts.len() > MAX_CAPTURE_HOSTS {
            return Err(ConfError::TooManyCaptureHosts);
        }
        let capture_hosts = CaptureHosts::parse(&hosts).map_err(ConfError::CaptureHost)?;
        if !allow && !capture_hosts.is_empty() {
            return Err(ConfError::CaptureHostsUseless);
        }
        let source = source_kind(merged)?;
        if let SourceKind::Sources(templates) = &source {
            let hostile = capture_in_host(templates, allow)?;
            if allow && hostile && capture_hosts.is_empty() {
                return Err(ConfError::CaptureHostsMissing);
            }
        }
        if merged.slots.len() > MAX_SLOTS {
            return Err(ConfError::TooManySlots);
        }
        if merged.slots.values().map(|slot| slot.value.weight()).sum::<usize>() > MAX_SLOT_WEIGHT {
            return Err(ConfError::SlotsTooBig);
        }
        Ok(Self {
            source,
            on_demand: merged.on_demand,
            start_timeout: delay(merged.start_timeout)?,
            close_after: delay(merged.close_after)?,
            max_readers: merged.max_readers.unwrap_or(0),
            override_publisher: merged.override_publisher.unwrap_or(true),
            fallback: merged.fallback.clone().filter(|target| !target.is_empty()),
            use_absolute_timestamp: merged.use_absolute_timestamp.unwrap_or(false),
            source_fingerprint: merged.source_fingerprint.clone().unwrap_or_default(),
            allow_capture_in_host: allow,
            capture_hosts,
            max_dynamic: merged.max_dynamic.unwrap_or(0),
            slots: merged.slots.clone(),
        })
    }

    /// The value of a family key, as the entry says it.
    pub fn slot(&self, key: &str) -> Option<&FamilyValue> {
        self.slots.get(key).map(|slot| &slot.value)
    }

    /// Every family key of the entry, by key.
    pub fn slots(&self) -> impl Iterator<Item = (&str, &Slot)> {
        self.slots.iter().map(|(key, slot)| (key.as_str(), slot))
    }

    /// The keys of one family.
    pub fn family(&self, family: Family) -> impl Iterator<Item = (&str, &FamilyValue)> {
        self.slots().filter(move |(_, slot)| slot.family == family).map(|(key, slot)| (key, &slot.value))
    }

    /// Whether a family key is set to something other than its empty value.
    pub fn slot_is_set(&self, key: &str) -> bool {
        self.slot(key).is_some_and(|value| !value.is_unset())
    }

    /// The sources the server pulls, empty for a publisher or a redirect.
    pub fn sources(&self) -> &[Template] {
        match &self.source {
            SourceKind::Sources(sources) => sources,
            _ => &[],
        }
    }

    /// `maxDynamic` as a limit: `None` when it is 0.
    pub fn dynamic_limit(&self) -> Option<u32> {
        (self.max_dynamic > 0).then_some(self.max_dynamic)
    }

    /// `maxReaders` as a limit: `None` when it is 0.
    pub fn reader_limit(&self) -> Option<u32> {
        (self.max_readers > 0).then_some(self.max_readers)
    }
}

/// Reads `source`, `sources` and `sourceRedirect` as one source kind.
fn source_kind(merged: &PathPartial) -> Result<SourceKind, ConfError> {
    let text = merged.source.as_ref().map_or(PUBLISHER, Secret::expose);
    let sources = merged.sources.as_deref().unwrap_or_default();
    let redirect = merged.source_redirect.as_ref().map_or("", Secret::expose);
    if !sources.is_empty() {
        if text != PUBLISHER {
            return Err(ConfError::SourcesAndSource);
        }
        if sources.len() > MAX_SOURCES {
            return Err(ConfError::TooManySources);
        }
        if !redirect.is_empty() {
            return Err(ConfError::RedirectUseless);
        }
        return sources
            .iter()
            .enumerate()
            .map(|(at, one)| parse_source(at + 1, one.expose()))
            .collect::<Result<_, _>>()
            .map(SourceKind::Sources);
    }
    match text {
        PUBLISHER if redirect.is_empty() => Ok(SourceKind::Publisher),
        REDIRECT => {
            if redirect.is_empty() {
                return Err(ConfError::RedirectMissing);
            }
            check_redirect(redirect)?;
            Ok(SourceKind::Redirect(Secret::new(redirect)))
        }
        _ if !redirect.is_empty() => Err(ConfError::RedirectUseless),
        "" => Err(ConfError::EmptySource),
        other => Ok(SourceKind::Sources(vec![parse_source(1, other)?])),
    }
}

/// A redirect target: `/name` or an RTSP URL.
fn check_redirect(target: &str) -> Result<(), ConfError> {
    let ok = match target.strip_prefix('/') {
        Some(name) => validate_client_path(name).is_ok(),
        None => {
            (target.starts_with("rtsp://") || target.starts_with("rtsps://"))
                && target.len() <= super::MAX_EXPANSION_LEN
                && !target.chars().any(|c| c.is_control() || c == ' ')
        }
    };
    if ok { Ok(()) } else { Err(ConfError::RedirectInvalid) }
}

/// One source: a template whose expansion, with every group and the name
/// filled, is a source the server reads.
fn parse_source(index: usize, text: &str) -> Result<Template, ConfError> {
    if text.trim().is_empty() {
        return Err(ConfError::EmptySource);
    }
    let template = Template::parse(text).map_err(|error| ConfError::Template { index, error })?;
    if text.starts_with("ffmpeg:") && template.uses_query() {
        return Err(ConfError::QueryInFfmpeg { index });
    }
    let probe = PathContext::new("probe/name", vec!["x".to_owned(); template.highest_group()], "");
    let expanded = template.expand(&probe).map_err(|error| ConfError::Template { index, error })?;
    SourceSpec::parse(&expanded).map_err(|_| ConfError::Source { index })?;
    Ok(template)
}

/// Whether a source puts a placeholder where a client would choose the
/// machine: refused unless the entry allows it.
fn capture_in_host(templates: &[Template], allow: bool) -> Result<bool, ConfError> {
    let mut found = false;
    for (at, template) in templates.iter().enumerate() {
        if template.placeholder_in_authority() {
            if !allow {
                return Err(ConfError::CaptureInHost { index: at + 1 });
            }
            found = true;
        }
    }
    Ok(found)
}

#[cfg(test)]
#[path = "conf_tests.rs"]
mod tests;
