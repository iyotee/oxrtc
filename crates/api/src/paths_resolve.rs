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
use oxrtc_core::paths::{ClientPathName, DynamicLimit, PathConf, PathTable, SourceKind, Via, expand_sources};
use oxrtc_core::spec::redact;
use serde::Serialize;

use crate::config::path_key;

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
    /// `bad_name`, `no_entry`, `bad_source`, `cap_reached`,
    /// `redirect_not_served` or `table_invalid`.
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
            // The hub says `Redirect` and no protocol turns it into an answer
            // yet (PE2, PE5): a client gets "not found".
            answer.reason = Some(Reason {
                code: "redirect_not_served",
                message: "this build reads sourceRedirect and no protocol answers a redirect yet".to_owned(),
            });
        }
        SourceKind::Sources(templates) => {
            answer.source = "pull";
            answer.templates = templates.iter().map(|t| redact(t.as_str())).collect();
            // What `Hub::resolve` builds, with its own code.
            let expanded = expand_sources(conf, name, found.captures(), query);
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
                    } else if !live && let Some(limit) = hub.dynamic_full(entry.text(), conf) {
                        let message = match limit {
                            DynamicLimit::Server(most) => format!(
                                "the hub already holds {most} streams made from paths, its limit (api.max_dynamic_streams)"
                            ),
                            DynamicLimit::Entry(most) => {
                                format!("this entry already has {most} streams, its limit (maxDynamic)")
                            }
                        };
                        answer.reason = Some(Reason { code: "cap_reached", message });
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
    if !answer.unserved.is_empty() {
        answer
            .notes
            .push("the keys listed as unserved are read and checked, and not applied to the stream yet".to_owned());
    }
    answer.accepted = answer.reason.is_none();
    answer
}

/// One entry of the table, for the web interface's page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Row {
    /// The place in the order a lookup tries the entries, from 1.
    pub(crate) position: usize,
    /// The key as the file writes it.
    pub(crate) conf_name: String,
    /// `plain`, `pattern` or `all_others`.
    pub(crate) kind: &'static str,
    /// `publisher`, `pull` or `redirect`.
    pub(crate) source: &'static str,
    /// The source templates, redacted.
    pub(crate) templates: Vec<String>,
    /// The families the entry sets a key of (`hooks`, `record`...).
    pub(crate) families: Vec<&'static str>,
    /// What the entry limits and holds.
    pub(crate) settings: Settings,
}

/// A stream of the hub and the entry that covers its name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Live {
    pub(crate) name: String,
    /// The entry's key, `None` for a stream no entry covers.
    pub(crate) conf_name: Option<String>,
    pub(crate) kind: &'static str,
    pub(crate) captures: Vec<String>,
}

/// The most live streams the page lists (the rest are counted).
pub(crate) const MAX_LIVE_ROWS: usize = 500;

/// The table in match order, and the live streams with their entries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Listing {
    pub(crate) entries: Vec<Row>,
    pub(crate) live: Vec<Live>,
    /// How many streams the hub holds (more than `live` when it is cut).
    pub(crate) live_count: usize,
}

/// The families of the keys `conf` sets that are not part of the stream's own
/// source (the page's flags), by name.
fn families(conf: &PathConf) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = unserved(conf).iter().map(|u| u.family).collect();
    out.sort_unstable();
    out.dedup();
    out
}

fn row_of(position: usize, entry: &oxrtc_core::paths::PathEntry) -> Row {
    let conf = entry.conf();
    let (source, templates) = match &conf.source {
        SourceKind::Publisher => ("publisher", Vec::new()),
        SourceKind::Redirect(target) => ("redirect", vec![redact(target.expose())]),
        SourceKind::Sources(list) => ("pull", list.iter().map(|t| redact(t.as_str())).collect()),
    };
    let kind = match entry.key() {
        oxrtc_core::paths::PathKey::Exact(_) => "plain",
        oxrtc_core::paths::PathKey::Pattern(_) => "pattern",
        oxrtc_core::paths::PathKey::AllOthers => "all_others",
    };
    Row {
        position,
        conf_name: entry.text().to_owned(),
        kind,
        source,
        templates,
        families: families(conf),
        settings: settings(conf),
    }
}

/// The table in match order with the hub's streams placed in it.
pub(crate) fn listing(table: &PathTable, hub: &Hub) -> Listing {
    let entries = table.in_match_order().enumerate().map(|(at, entry)| row_of(at + 1, entry)).collect();
    let mut streams = hub.streams();
    streams.sort_by(|a, b| a.name().cmp(b.name()));
    let live_count = streams.len();
    let live = streams
        .iter()
        .take(MAX_LIVE_ROWS)
        .map(|stream| match table.find(stream.name()) {
            Ok(found) => Live {
                name: redact(stream.name()),
                conf_name: Some(found.entry().text().to_owned()),
                kind: kind_of(found.via()),
                captures: found.captures().to_vec(),
            },
            Err(_) => Live { name: redact(stream.name()), conf_name: None, kind: "none", captures: Vec::new() },
        })
        .collect();
    Listing { entries, live, live_count }
}
