//! The dry run: what the path table does with a name, and why not
//! (N-PATHS-REGEX PA3).
//!
//! MediaMTX answers "why does my camera not appear" in its log, once, at the
//! moment a client asks (`path 'x' is not configured`). Here the operator asks
//! beforehand: [`resolve`] takes a name and the query a reader would send and
//! returns the entry the table selects, the captures, the sources as they
//! would be expanded (redacted), the settings in force, the keys that are read
//! and not applied yet, and the first reason the name would be refused. It
//! creates nothing, connects to nothing and starts nothing: it reads the table
//! of the file ([`crate::paths_table`]), the hub's counts and the hub's own
//! check of a source ([`oxrtc_core::Hub::check`], the one `PUT /api/streams`
//! ends in).
//!
//! The answer is oxrtc's, so it is snake_case like the rest of the native API;
//! only MediaMTX's runtime path object keeps its camelCase.

use oxrtc_core::Hub;
use oxrtc_core::paths::{ClientPathName, PathConf, PathContext, PathTable, SourceKind, Via};
use oxrtc_core::spec::redact;
use serde::Serialize;

use crate::config::path_key;

/// Whether the hub makes a stream from a pattern's entry when a client asks
/// (N-PATHS-REGEX PC3). It does not yet: the dry run says what the table
/// selects, and says so while this is `false`.
pub(crate) const HUB_CREATES_FROM_PATTERNS: bool = false;

/// The keys of an entry this build applies to a stream. Every other key an
/// entry sets is read and checked, and listed by the dry run as not applied.
/// PC4 (the on-demand family, `maxReaders`) and the family lanes extend it.
const APPLIED: &[&str] = &["source", "sources", "sourceOnDemand"];

/// The longest name the route takes (a name longer than a client path is
/// refused with a reason, but is not echoed without bound).
pub(crate) const MAX_ASKED_NAME: usize = 1024;

/// A refusal: a stable code and the words.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Reason {
    /// `bad_name`, `no_entry`, `bad_source`, `cap_reached` or `table_invalid`.
    pub(crate) code: &'static str,
    /// What to change.
    pub(crate) message: String,
}

/// One key that is read and not applied.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Unserved {
    pub(crate) key: String,
    pub(crate) family: &'static str,
}

/// The settings in force on the entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Settings {
    pub(crate) max_readers: u32,
    pub(crate) on_demand: Option<bool>,
    pub(crate) start_timeout_ms: u64,
    pub(crate) close_after_ms: u64,
    pub(crate) override_publisher: bool,
    pub(crate) use_absolute_timestamp: bool,
    pub(crate) max_dynamic: u32,
    pub(crate) fallback: Option<String>,
}

/// The answer of the dry run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Resolution {
    /// The name asked, redacted.
    pub(crate) name: String,
    /// Whether a client asking for it would be served by the table.
    pub(crate) accepted: bool,
    /// `plain`, `pattern`, `all_others`, `stream` (a stream with no entry) or `none`.
    pub(crate) kind: &'static str,
    /// The key of the entry as the file writes it.
    pub(crate) conf_name: Option<String>,
    /// What the key's groups captured, `$G1` first.
    pub(crate) captures: Vec<String>,
    /// `publisher`, `pull`, `redirect` or `none`.
    pub(crate) source: &'static str,
    /// The entry's source templates, redacted.
    pub(crate) templates: Vec<String>,
    /// The sources as they would be expanded for this name, redacted.
    pub(crate) sources: Vec<String>,
    /// The redirect target, redacted.
    pub(crate) redirect: Option<String>,
    /// The settings in force.
    pub(crate) settings: Option<Settings>,
    /// The keys the entry sets that this build reads and does not apply.
    pub(crate) unserved: Vec<Unserved>,
    /// Whether a stream of this name exists now.
    pub(crate) live: bool,
    /// Why the name would be refused.
    pub(crate) reason: Option<Reason>,
    /// What else the operator should know.
    pub(crate) notes: Vec<String>,
}

impl Resolution {
    fn none(name: &str, live: bool, reason: Reason) -> Self {
        Self {
            name: redact(name),
            accepted: false,
            kind: "none",
            conf_name: None,
            captures: Vec::new(),
            source: "none",
            templates: Vec::new(),
            sources: Vec::new(),
            redirect: None,
            settings: None,
            unserved: Vec::new(),
            live,
            reason: Some(reason),
            notes: Vec::new(),
        }
    }
}

fn millis(delay: std::time::Duration) -> u64 {
    u64::try_from(delay.as_millis()).unwrap_or(u64::MAX)
}

fn settings(conf: &PathConf) -> Settings {
    Settings {
        max_readers: conf.max_readers,
        on_demand: conf.on_demand,
        start_timeout_ms: millis(conf.start_timeout),
        close_after_ms: millis(conf.close_after),
        override_publisher: conf.override_publisher,
        use_absolute_timestamp: conf.use_absolute_timestamp,
        max_dynamic: conf.max_dynamic,
        fallback: conf.fallback.as_ref().map(|target| redact(target.expose())),
    }
}

/// The keys `conf` sets that [`APPLIED`] does not list. The typed fields are
/// compared with their defaults: the table keeps the merged value, not whether
/// the file wrote it.
fn unserved(conf: &PathConf) -> Vec<Unserved> {
    let general = |key: &str| Unserved { key: key.to_owned(), family: "general" };
    let mut out = Vec::new();
    if conf.max_readers != 0 {
        out.push(general("maxReaders"));
    }
    if !conf.override_publisher {
        out.push(general("overridePublisher"));
    }
    if conf.fallback.is_some() {
        out.push(general("fallback"));
    }
    if conf.use_absolute_timestamp {
        out.push(general("useAbsoluteTimestamp"));
    }
    if !conf.source_fingerprint.is_empty() {
        out.push(general("sourceFingerprint"));
    }
    if matches!(conf.source, SourceKind::Redirect(_)) {
        out.push(Unserved { key: "source".to_owned(), family: "redirect" });
    }
    for (key, slot) in conf.slots() {
        if slot.value.is_unset() || APPLIED.contains(&key) {
            continue;
        }
        let family = path_key(key).map_or("general", |spec| spec.family.name());
        out.push(Unserved { key: key.to_owned(), family });
    }
    out
}

fn kind_of(via: Via) -> &'static str {
    match via {
        Via::Exact => "plain",
        Via::Pattern => "pattern",
        Via::AllOthers => "all_others",
    }
}

/// What the table does with `name` for a reader that sends `query`.
pub(crate) fn resolve(
    table: &Result<std::sync::Arc<PathTable>, String>,
    hub: &Hub,
    name: &str,
    query: &str,
) -> Resolution {
    let live = hub.get(name).is_some();
    let table = match table {
        Ok(table) => table,
        Err(why) => {
            let message = format!("the paths: section cannot be turned into a table: {why}");
            return Resolution::none(name, live, Reason { code: "table_invalid", message });
        }
    };
    let found = match table.find(name) {
        Ok(found) => found,
        Err(_) if live => {
            let mut answer = Resolution::none(name, live, Reason { code: "no_entry", message: String::new() });
            answer.accepted = true;
            answer.kind = "stream";
            answer.reason = None;
            answer
                .notes
                .push("a stream of `streams:` or one made through the API: no `paths:` entry covers it".to_owned());
            return answer;
        }
        Err(_) => {
            let reason = match ClientPathName::parse(name) {
                Err(error) => Reason { code: "bad_name", message: format!("not a name a client can ask for: {error}") },
                Ok(_) => Reason {
                    code: "no_entry",
                    message: "no entry of paths: matches this name: add an entry, a pattern or all_others".to_owned(),
                },
            };
            return Resolution::none(name, live, reason);
        }
    };
    let conf = found.conf();
    let entry = found.entry();
    let mut answer = Resolution::none(name, live, Reason { code: "no_entry", message: String::new() });
    answer.reason = None;
    answer.kind = kind_of(found.via());
    answer.conf_name = Some(entry.text().to_owned());
    answer.captures = found.captures().to_vec();
    answer.settings = Some(settings(conf));
    answer.unserved = unserved(conf);
    match &conf.source {
        SourceKind::Publisher => answer.source = "publisher",
        SourceKind::Redirect(target) => {
            answer.source = "redirect";
            answer.redirect = Some(redact(target.expose()));
        }
        SourceKind::Sources(templates) => {
            answer.source = "pull";
            answer.templates = templates.iter().map(|t| redact(t.as_str())).collect();
            let context = PathContext::new(name, found.captures().to_vec(), query);
            let expanded: Result<Vec<String>, _> = templates.iter().map(|t| t.expand(&context)).collect();
            match expanded {
                Err(error) => {
                    answer.reason = Some(Reason {
                        code: "bad_source",
                        message: format!("a source cannot be built for this name: {error}"),
                    });
                }
                Ok(list) => {
                    answer.sources = list.iter().map(|s| redact(s)).collect();
                    if let Err(error) = hub.check(name, &list) {
                        answer.reason = Some(Reason {
                            code: "bad_source",
                            message: redact(&format!("the hub refuses the source: {error}")),
                        });
                    } else if !live && hub.len() >= hub.limits().max_streams {
                        answer.reason = Some(Reason {
                            code: "cap_reached",
                            message: format!(
                                "the hub already holds {} streams, its limit (limits.max_streams)",
                                hub.len()
                            ),
                        });
                    }
                }
            }
        }
    }
    if !HUB_CREATES_FROM_PATTERNS && !live && matches!(answer.kind, "pattern" | "all_others") && answer.source == "pull"
    {
        answer.notes.push(
            "the hub does not create a stream from a pattern yet (N-PATHS-REGEX PC3): a request for this name answers 404 until it does"
                .to_owned(),
        );
    }
    if !answer.unserved.is_empty() {
        answer
            .notes
            .push("the keys listed as unserved are read and checked, and not applied to the stream yet".to_owned());
    }
    answer.accepted = answer.reason.is_none();
    answer
}
