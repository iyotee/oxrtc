//! Environment overrides, `OXRTC_<SECTION>_<KEY>` (F22KY3, MediaMTX's way).
//!
//! The environment is the last piece of the configuration: it beats every
//! file, inline text and `-c key=value`, as a Docker `-e` beats the file in
//! the image. A variable is matched against the key registry, not by
//! reflection: `OXRTC_API_MAX_CONNECTIONS_PER_IP` is `api.max_connections_per_ip`
//! because the registry has that row, so the underscores inside a key's name
//! are not ambiguous. The forms:
//!
//! - a scalar by its kind (`OXRTC_API_LISTEN=:1984`, `OXRTC_APP_STRICT=yes`);
//! - a list of text by commas (`OXRTC_WEBRTC_CANDIDATES=192.168.1.20,203.0.113.5:8555`),
//!   an empty value being an empty list;
//! - a list of maps by index (`OXRTC_WEBRTC_ICE_SERVERS_0_URLS`, `_0_USERNAME`);
//! - a map by the name, in lower case (`OXRTC_STREAMS_GARDEN=rtsp://...` is the
//!   stream `garden`; `OXRTC_LOG_RTSP=debug`; `OXRTC_FFMPEG_MJPEG=...`);
//!   a stream's sources are `OXRTC_STREAMS_GARDEN_0` to `_7`, a comma never
//!   splitting one;
//! - the keys of a path ([`super::overrides_paths`]).
//!
//! Errors name the variable and never its value. A variable that matches
//! nothing is a warning naming it (MediaMTX ignores it silently); a variable
//! that sets a secret registers its value so that no log shows it.

use std::collections::BTreeMap;

use serde_norway::{Mapping, Value};

use super::ConfigError;
use super::keys::{self, Key, Kind};
use super::overrides_paths;
use super::overrides_value::{self as value, convert};

/// The prefix of every variable read.
pub const PREFIX: &str = "OXRTC_";

/// Most variables scanned.
pub const MAX_VARIABLES: usize = 4096;

/// Longest value of a variable, in bytes.
pub const MAX_VALUE_BYTES: usize = 64 * 1024;

/// Most sources one stream takes from `_0` to `_7`.
pub const MAX_STREAM_SOURCES: usize = 8;

/// Most entries of a list of maps (`webrtc.ice_servers`).
pub const MAX_RECORDS: usize = 32;

/// Variables of oxrtc that are not configuration: the tools' paths, the
/// daemon's marker and the test harness's switches. A registry constant: a
/// row of the key registry may not take one of these names.
pub const RESERVED: [&str; 13] = [
    "OXRTC_CONFIG",
    "OXRTC_CONFKEY",
    "OXRTC_FFMPEG",
    "OXRTC_FFPROBE",
    "OXRTC_GO2RTC",
    "OXRTC_MEDIAMTX",
    "OXRTC_DAEMON_CHILD",
    "OXRTC_NO_SKIP",
    "OXRTC_PROPTEST_CASES",
    "OXRTC_BIN",
    "OXRTC_PYTHON",
    "OXRTC_PLAYWRIGHT_FROM",
    "OXRTC_BROWSER_CHANNEL",
];

/// Prefixes of the bench's and the proofs' own variables.
pub const RESERVED_PREFIXES: [&str; 4] = ["OXRTC_BENCH_", "OXRTC_REAL_", "OXRTC_TEST_", "OXRTC_MP4_"];

/// Whether `name` (any case) is no configuration.
pub fn is_reserved(name: &str) -> bool {
    let up = name.to_ascii_uppercase();
    RESERVED.contains(&up.as_str()) || RESERVED_PREFIXES.iter().any(|prefix| up.starts_with(prefix))
}

/// One part of the environment's tree, with where it came from.
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    /// The variable (or the first of the variables) that made it.
    pub name: String,
    /// A document holding only the keys it sets.
    pub tree: Value,
}

/// What the environment adds to the configuration.
#[derive(Debug, Clone, Default)]
pub struct Applied {
    /// The keys it sets, one piece per key (a stream's sources, a list of
    /// maps, are one).
    pub pieces: Vec<Piece>,
    /// Variables that match nothing, and the like.
    pub warnings: Vec<String>,
    /// Values of the keys that are credentials, to hide from every log.
    pub secrets: Vec<String>,
}

/// The `OXRTC_*` variables of this process. A name or a value that is not
/// Unicode is an error naming the variable (never its bytes).
pub fn from_process() -> Result<Vec<(String, String)>, ConfigError> {
    let mut out = Vec::new();
    for (name, value) in std::env::vars_os() {
        let upper = name.to_string_lossy().to_ascii_uppercase();
        if !upper.starts_with(PREFIX) {
            continue;
        }
        let shown = name.to_string_lossy().into_owned();
        let (Some(name), Some(value)) = (name.to_str(), value.to_str()) else {
            return Err(ConfigError::Invalid(format!("{shown}: a value that is not Unicode text")));
        };
        if out.len() == MAX_VARIABLES {
            return Err(ConfigError::Invalid(format!("more than {MAX_VARIABLES} {PREFIX}* variables")));
        }
        out.push((name.to_owned(), value.to_owned()));
    }
    Ok(out)
}

/// Where a variable's value goes.
enum Slot {
    /// One key.
    Key,
    /// One source of a stream, by its index.
    Source(usize),
    /// A field of an entry of a list of maps.
    Field(usize, String),
}

/// How to read a variable's text.
#[derive(Clone, Copy)]
enum Conv {
    Registry(Kind),
    Path(super::paths_keys::Kind),
    Source,
}

struct Resolved {
    /// The path of the key (of the list, for a field).
    path: Vec<String>,
    slot: Slot,
    conv: Conv,
    secret: bool,
}

/// What a registry row looks like as a variable's name.
struct Pattern {
    before: Vec<String>,
    after: Vec<String>,
    wild: Wild,
    head: String,
    tail: String,
    kind: Kind,
    secret: bool,
    source: bool,
    keep_case: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Wild {
    No,
    Name,
    Index,
}

fn flat(parts: &[String]) -> String {
    parts.iter().map(|part| part.to_ascii_uppercase()).collect::<Vec<_>>().join("_")
}

fn pattern(key: &'static Key, kind: Kind, extra_name: bool) -> Pattern {
    let (mut before, mut after, mut wild) = (Vec::new(), Vec::new(), Wild::No);
    for segment in key.path.split('.') {
        let side = if wild == Wild::No { &mut before } else { &mut after };
        if segment.starts_with('<') {
            wild = Wild::Name;
        } else if let Some(list) = segment.strip_suffix("[]") {
            side.push(list.to_owned());
            wild = Wild::Index;
        } else {
            side.push(segment.to_owned());
        }
    }
    if extra_name {
        wild = Wild::Name;
    }
    let head = match wild {
        Wild::No => flat(&before),
        _ => format!("{}_", flat(&before)),
    };
    let tail = if after.is_empty() { String::new() } else { format!("_{}", flat(&after)) };
    let source = wild == Wild::Name && matches!(kind, Kind::OneOrMany(Kind::Text));
    Pattern { before, after, wild, head, tail, kind, secret: key.secret, source, keep_case: key.section() == "env" }
}

/// Every row of the registry that a variable can set.
fn patterns() -> Vec<Pattern> {
    let rows: Vec<&'static Key> = keys::all().collect();
    let has_children = |key: &Key| rows.iter().any(|other| other.path.starts_with(&format!("{}.", key.path)));
    rows.iter()
        .filter(|key| key.section() != "paths")
        // A second name inside the path (`hooks.endpoints.<name>.headers.<header>`) is a header's
        // name: it holds a `-` that a variable's name cannot carry on every shell.
        .filter(|key| key.path.matches('<').count() < 2)
        .filter_map(|key| match key.kind {
            Kind::Records => None,
            Kind::Section if has_children(key) => None,
            Kind::Section => Some(pattern(key, Kind::Text, true)),
            kind => Some(pattern(key, kind, false)),
        })
        .collect()
}

/// The part of the name a wildcard stands for, when `rest` fits the pattern.
fn middle<'a>(p: &Pattern, rest: &'a str) -> Option<&'a str> {
    if p.wild == Wild::No {
        return (rest == p.head).then_some("");
    }
    let mid = rest.strip_prefix(p.head.as_str())?.strip_suffix(p.tail.as_str())?;
    let ok = match p.wild {
        Wild::Index => !mid.is_empty() && mid.len() <= 3 && mid.bytes().all(|b| b.is_ascii_digit()),
        _ => !mid.is_empty() && mid.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'),
    };
    ok.then_some(mid)
}

/// What `rest` (the variable's name after the prefix, in capitals) sets.
fn resolve(table: &[Pattern], rest: &str) -> Result<Option<Resolved>, String> {
    let found = table
        .iter()
        .filter_map(|p| middle(p, rest).map(|mid| (p, mid)))
        .max_by_key(|(p, _)| (p.wild == Wild::No, p.head.len() + p.tail.len()));
    let Some((p, mid)) = found else {
        return Ok(overrides_paths::resolve(rest).map(|t| Resolved {
            path: t.path,
            slot: Slot::Key,
            conv: Conv::Path(t.spec.kind),
            secret: overrides_paths::is_secret(t.spec.kind),
        }));
    };
    let mut path = p.before.clone();
    let named = |text: &str| if p.keep_case { text.to_owned() } else { text.to_ascii_lowercase() };
    let (slot, conv) = match p.wild {
        Wild::No => (Slot::Key, Conv::Registry(p.kind)),
        Wild::Index => {
            let index: usize = mid.parse().map_err(|_| "an index is a whole number".to_owned())?;
            if index >= MAX_RECORDS {
                return Err(format!("an index is from 0 to {}", MAX_RECORDS - 1));
            }
            let field = p.after.first().cloned().unwrap_or_default();
            (Slot::Field(index, field), Conv::Registry(p.kind))
        }
        Wild::Name => {
            let (name, index) = split_index(mid).filter(|_| p.source).unwrap_or((mid, None));
            path.push(named(name));
            path.extend(p.after.iter().cloned());
            let slot = index.map_or(Slot::Key, Slot::Source);
            (slot, if p.source { Conv::Source } else { Conv::Registry(p.kind) })
        }
    };
    Ok(Some(Resolved { path, slot, conv, secret: p.secret && !p.source }))
}

/// `CAM_3` is the source 3 of `cam`; a number of more than one digit or of 8
/// and more is part of the name (`CAM_12` is the stream `cam_12`).
fn split_index(mid: &str) -> Option<(&str, Option<usize>)> {
    let (name, digit) = mid.rsplit_once('_')?;
    let index = digit.parse::<usize>().ok().filter(|n| digit.len() == 1 && *n < MAX_STREAM_SOURCES)?;
    (!name.is_empty()).then_some((name, Some(index)))
}

/// What a group of variables says about one key.
enum Group {
    One(String, Value),
    Sources(BTreeMap<usize, (String, Value)>),
    Records(BTreeMap<usize, BTreeMap<String, (String, Value)>>),
}

fn conflict(path: &[String], a: &str, b: &str) -> ConfigError {
    ConfigError::Invalid(format!("{a} and {b} both set {}", path.join(".")))
}

fn first_of(group: &Group) -> &str {
    match group {
        Group::One(name, _) => name,
        Group::Sources(map) => map.values().next().map_or("", |(name, _)| name),
        Group::Records(map) => map.values().flat_map(BTreeMap::values).next().map_or("", |(name, _)| name),
    }
}

fn tree(path: &[String], leaf: Value) -> Value {
    path.iter().rev().fold(leaf, |inner, key| {
        let mut map = Mapping::new();
        map.insert(Value::from(key.as_str()), inner);
        Value::Mapping(map)
    })
}

/// The pieces, warnings and secrets the variables `vars` (name, value) make.
pub fn apply(vars: &[(String, String)]) -> Result<Applied, ConfigError> {
    let table = patterns();
    let mut sorted: Vec<&(String, String)> = vars.iter().collect();
    sorted.sort();
    let mut out = Applied::default();
    let mut groups: BTreeMap<String, (Vec<String>, Group)> = BTreeMap::new();
    for (name, text) in sorted {
        let Some(rest) = name.to_ascii_uppercase().strip_prefix(PREFIX).map(str::to_owned) else { continue };
        if is_reserved(name) {
            continue;
        }
        let fail = |message: String| ConfigError::Invalid(format!("{name}: {message}"));
        if text.len() > MAX_VALUE_BYTES {
            return Err(fail(format!("a value of at most {MAX_VALUE_BYTES} bytes")));
        }
        let Some(target) = resolve(&table, &rest).map_err(fail)? else {
            out.warnings.push(format!("unknown key {name}: the environment variable names no key (ignored)"));
            continue;
        };
        let read = match target.conv {
            Conv::Registry(kind) => convert(&kind, text),
            Conv::Path(kind) => overrides_paths::convert(kind, text),
            Conv::Source => value::source(text),
        };
        let leaf = read.map_err(fail)?;
        if target.secret && !text.trim().is_empty() {
            out.secrets.push(text.trim().to_owned());
        }
        let key = target.path.join(".");
        let slot = groups.entry(key).or_insert_with(|| {
            let group = match target.slot {
                Slot::Key => Group::One(name.clone(), leaf.clone()),
                Slot::Source(_) => Group::Sources(BTreeMap::new()),
                Slot::Field(..) => Group::Records(BTreeMap::new()),
            };
            (target.path.clone(), group)
        });
        match (&mut slot.1, target.slot) {
            (Group::One(first, _), Slot::Key) if first == name => {}
            (Group::One(first, _), Slot::Key | Slot::Source(_)) => return Err(conflict(&target.path, first, name)),
            (Group::Sources(map), Slot::Source(index)) => {
                if let Some((first, _)) = map.insert(index, (name.clone(), leaf)) {
                    return Err(conflict(&target.path, &first, name));
                }
            }
            (Group::Records(map), Slot::Field(index, field)) => {
                if let Some((first, _)) = map.entry(index).or_default().insert(field, (name.clone(), leaf)) {
                    return Err(conflict(&target.path, &first, name));
                }
            }
            (group, _) => return Err(conflict(&target.path, first_of(group), name)),
        }
    }
    out.pieces = groups.into_values().map(|(path, group)| piece(&path, group)).collect();
    Ok(out)
}

/// The document one group of variables makes.
fn piece(path: &[String], group: Group) -> Piece {
    let name = first_of(&group).to_owned();
    let leaf = match group {
        Group::One(_, value) => value,
        Group::Sources(map) => Value::Sequence(map.into_values().map(|(_, value)| value).collect()),
        Group::Records(map) => Value::Sequence(
            map.into_values()
                .map(|fields| {
                    let mut entry = Mapping::new();
                    for (field, (_, value)) in fields {
                        entry.insert(Value::from(field), value);
                    }
                    Value::Mapping(entry)
                })
                .collect(),
        ),
    };
    Piece { name, tree: tree(path, leaf) }
}

#[cfg(test)]
#[path = "overrides_tests.rs"]
mod tests;
