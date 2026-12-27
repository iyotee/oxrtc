//! The effective configuration, written for the operator (F22LD3).
//!
//! `oxrtc --print-config` and `GET /api/config?effective` show the merged
//! document the server runs on: every source merged, every `${NAME}`
//! replaced, the registry's defaults filled in for what nobody set, and every
//! leaf followed by the place it came from (`# source 2: /etc/oxrtc/extra.yaml`,
//! `# default`). It NEVER shows a secret: a key the registry marks secret, a
//! value of the `env:` section, and anything [`oxrtc_core::spec::redact`] hides
//! (the user information of a URL, a secret query value, a value the process
//! registered as a secret) is written `***`. The file route shows the file as
//! written; this one is for reading and sharing.
//!
//! The text is YAML a source can be fed back: `***` is not a credential, and
//! [`refuse_masks`] says so when a load meets one.

use std::collections::BTreeMap;

use serde_norway::{Mapping, Value};

use super::ConfigError;
use super::key_paths::{child, key_text};
use super::keys::{self, Kind};
use super::paths_keys;
use super::provenance::Provenance;

/// What replaces a secret.
pub const MASK: &str = "***";

/// Deepest nesting written; the parser stops at 128, a table built by hand
/// is not trusted to.
const MAX_DEPTH: usize = 128;

/// Where a leaf came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// The source of that number (from 1) wrote it last.
    Source(usize),
    /// An `OXRTC_*` variable of the process (F22KY3).
    Env(String),
    /// Nobody set it: the registry's default.
    Default,
}

/// The configuration as it runs, secrets hidden, with its provenance.
#[derive(Debug, Clone)]
pub struct Effective {
    tree: Value,
    origins: BTreeMap<String, Origin>,
    sources: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Seg {
    Key(String),
    Index,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    /// Written as it is (after the redaction every text gets).
    Open,
    /// Replaced by [`MASK`], whatever it is.
    Mask,
}

/// One row of the registry that is secret, as the segments to match.
struct Row {
    segments: Vec<(&'static str, bool)>,
    /// `streams.<name>`: the value is a URL, redacted rather than replaced.
    url_values: bool,
}

fn secret_rows() -> Vec<Row> {
    keys::all()
        .filter(|key| key.secret)
        .map(|key| Row {
            segments: key
                .path
                .split('.')
                .map(|part| match part.strip_suffix("[]") {
                    Some(name) => (name, true),
                    None => (part, false),
                })
                .collect(),
            url_values: key.is_any_name(),
        })
        .collect()
}

/// Whether `row` names `segs` or one of its parents (`streams.<name>` names
/// `streams.garden[]` too).
fn names(row: &Row, segs: &[Seg]) -> bool {
    let mut at = segs.iter();
    for (name, list) in &row.segments {
        match at.next() {
            Some(Seg::Key(key)) if *name == "<name>" || key == name => {}
            _ => return false,
        }
        if *list && at.next() != Some(&Seg::Index) {
            return false;
        }
    }
    true
}

fn class_of(rows: &[Row], segs: &[Seg]) -> Class {
    if matches!(segs, [Seg::Key(first), _, ..] if first == "env") {
        return Class::Mask;
    }
    if rows.iter().any(|row| !row.url_values && names(row, segs)) || is_path_secret(segs) || is_credential_header(segs)
    {
        Class::Mask
    } else {
        Class::Open
    }
}

/// `paths.<name>.<key>` and `pathDefaults.<key>` where the path key table says
/// the value is a secret or a credential (`readPass`, `srtReadPassphrase`,
/// `whepBearerToken`): the table is not part of the registry, so the rows do
/// not know them.
fn is_path_secret(segs: &[Seg]) -> bool {
    let key = match segs {
        [Seg::Key(top), Seg::Key(_), Seg::Key(key)] if top == "paths" => key,
        [Seg::Key(top), Seg::Key(key)] if top == "pathDefaults" => key,
        _ => return false,
    };
    matches!(paths_keys::spec(key).map(|spec| spec.kind), Some(paths_keys::Kind::Secret | paths_keys::Kind::Credential))
}

/// A web hook's header whose name says it carries a credential
/// (`hooks.endpoints.<name>.headers.<header>` is not a secret key, a
/// credential belongs in `headers_env`, but the load does not refuse one).
fn is_credential_header(segs: &[Seg]) -> bool {
    const WORDS: [&str; 9] = ["auth", "cookie", "token", "key", "secret", "pass", "credential", "signature", "session"];
    match segs {
        [Seg::Key(a), Seg::Key(b), Seg::Key(_), Seg::Key(c), Seg::Key(header)]
            if a == "hooks" && b == "endpoints" && c == "headers" =>
        {
            let header = header.to_ascii_lowercase();
            WORDS.iter().any(|word| header.contains(word))
        }
        _ => false,
    }
}

fn is_url_value(rows: &[Row], segs: &[Seg]) -> bool {
    rows.iter().any(|row| row.url_values && names(row, segs))
}

impl Effective {
    /// The configuration of `tree` (the merged document), whose leaves came
    /// from `provenance`; `sources` names the sources, the first is number 1.
    pub fn new(tree: &Value, provenance: &Provenance, sources: Vec<String>) -> Self {
        let mut tree = match tree {
            Value::Mapping(_) => tree.clone(),
            _ => Value::Mapping(Mapping::new()),
        };
        let mut origins: BTreeMap<String, Origin> =
            provenance.leaves().into_iter().map(|(path, number)| (path, Origin::Source(number))).collect();
        // The defaults after the hiding: they are the registry's, never a
        // secret, and the hiding would take a port number that some test or
        // some password happens to share for one.
        hide_secrets(&mut tree, &mut Vec::new(), &secret_rows(), 0);
        fill_defaults(&mut tree, &mut origins);
        Self { tree, origins, sources }
    }

    /// Marks `path` as set by the environment variable `variable`.
    pub fn from_env(&mut self, path: &str, variable: &str) {
        self.origins.insert(path.to_owned(), Origin::Env(variable.to_owned()));
    }

    /// The document with secrets hidden.
    pub fn tree(&self) -> &Value {
        &self.tree
    }

    /// What a leaf's origin is called: `source 2: /etc/oxrtc/extra.yaml`,
    /// `env OXRTC_API_LISTEN`, `default`.
    pub fn describe(&self, origin: &Origin) -> String {
        match origin {
            Origin::Source(number) => {
                let name = number.checked_sub(1).and_then(|index| self.sources.get(index));
                match name {
                    Some(name) => format!("source {number}: {}", plain(name)),
                    None => format!("source {number}"),
                }
            }
            Origin::Env(variable) => format!("env {}", plain(variable)),
            Origin::Default => "default".to_owned(),
        }
    }

    /// The YAML text: one leaf per line, its origin after it.
    pub fn to_yaml(&self) -> String {
        let mut out = String::new();
        if let Value::Mapping(map) = &self.tree {
            if map.is_empty() {
                out.push_str("{}\n");
            }
            self.emit_map(&mut out, map, 0, "", 0);
        }
        out
    }

    /// The tree with its provenance: `{"config": {...}, "provenance": {path:
    /// "source 1: x.yaml"}, "sources": ["x.yaml"]}`.
    pub fn to_json(&self) -> serde_json::Value {
        let provenance: serde_json::Map<String, serde_json::Value> = self
            .origins
            .iter()
            .map(|(path, origin)| (path.clone(), serde_json::Value::String(self.describe(origin))))
            .collect();
        serde_json::json!({
            "config": serde_json::to_value(&self.tree).unwrap_or(serde_json::Value::Null),
            "provenance": provenance,
            "sources": self.sources.iter().map(|s| plain(s)).collect::<Vec<_>>(),
        })
    }

    fn comment(&self, path: &str) -> String {
        self.origins.get(path).map(|origin| format!("  # {}", self.describe(origin))).unwrap_or_default()
    }

    fn emit_map(&self, out: &mut String, map: &Mapping, indent: usize, path: &str, depth: usize) {
        let pad = " ".repeat(indent);
        for (key, value) in map {
            let name = key_text(key);
            let here = child(path, &name);
            let key = scalar(key);
            match value {
                Value::Mapping(inner) if !inner.is_empty() && depth < MAX_DEPTH => {
                    out.push_str(&format!("{pad}{key}:\n"));
                    self.emit_map(out, inner, indent + 2, &here, depth + 1);
                }
                Value::Mapping(_) => out.push_str(&format!("{pad}{key}: {{}}{}\n", self.comment(&here))),
                Value::Sequence(items) if !items.is_empty() && depth < MAX_DEPTH => {
                    out.push_str(&format!("{pad}{key}:{}\n", self.comment(&here)));
                    self.emit_items(out, items, indent + 2, &here, depth + 1);
                }
                Value::Sequence(_) => out.push_str(&format!("{pad}{key}: []{}\n", self.comment(&here))),
                other => out.push_str(&format!("{pad}{key}: {}{}\n", scalar(other), self.comment(&here))),
            }
        }
    }

    fn emit_items(&self, out: &mut String, items: &[Value], indent: usize, path: &str, depth: usize) {
        let pad = " ".repeat(indent);
        for item in items {
            match item {
                Value::Mapping(inner) if !inner.is_empty() && depth < MAX_DEPTH => {
                    out.push_str(&format!("{pad}-\n"));
                    self.emit_map(out, inner, indent + 2, path, depth + 1);
                }
                Value::Sequence(inner) if !inner.is_empty() && depth < MAX_DEPTH => {
                    out.push_str(&format!("{pad}-\n"));
                    self.emit_items(out, inner, indent + 2, path, depth + 1);
                }
                Value::Mapping(_) => out.push_str(&format!("{pad}- {{}}\n")),
                Value::Sequence(_) => out.push_str(&format!("{pad}- []\n")),
                other => out.push_str(&format!("{pad}- {}\n", scalar(other))),
            }
        }
    }
}

/// A name for a comment or a message: one line, no control characters.
fn plain(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(512).collect()
}

/// One scalar as YAML reads it back, on one line.
fn scalar(value: &Value) -> String {
    match value {
        Value::Null => "null".to_owned(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(text) => {
            let plain = text.chars().all(|c| !c.is_control());
            let yaml = if plain { serde_norway::to_string(text).ok() } else { None };
            match yaml.map(|y| y.trim_end().to_owned()) {
                Some(line) if !line.contains('\n') => line,
                _ => serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_owned()),
            }
        }
        other => serde_json::to_string(&other).unwrap_or_else(|_| "null".to_owned()),
    }
}

/// The registry's defaults for what the tree does not say.
fn fill_defaults(tree: &mut Value, origins: &mut BTreeMap<String, Origin>) {
    for key in keys::all() {
        let Some(text) = key.default else { continue };
        if key.is_named() || key.path.contains("[]") || matches!(key.kind, Kind::Section) {
            continue;
        }
        let Some(value) = typed(&key.kind, text) else { continue };
        let parts: Vec<&str> = key.path.split('.').collect();
        if insert_missing(tree, &parts, value) {
            origins.insert(parts.iter().fold(String::new(), |path, part| child(&path, part)), Origin::Default);
        }
    }
}

/// A default's text as the value a file would hold.
fn typed(kind: &Kind, text: &str) -> Option<Value> {
    match kind {
        Kind::Bool => text.parse::<bool>().ok().map(Value::Bool),
        Kind::Int { .. } => text.parse::<u64>().ok().map(|n| Value::Number(n.into())),
        Kind::List(_) | Kind::OneOrMany(_) | Kind::Origins | Kind::Ports | Kind::Records | Kind::Any => {
            serde_norway::from_str::<Value>(text).ok().filter(|v| !matches!(v, Value::Null))
        }
        _ => Some(Value::String(text.to_owned())),
    }
}

/// Sets `parts` to `value` when nothing is there; whether it did.
fn insert_missing(tree: &mut Value, parts: &[&str], value: Value) -> bool {
    let Value::Mapping(map) = tree else { return false };
    let Some((first, rest)) = parts.split_first() else { return false };
    let key = Value::String((*first).to_owned());
    if rest.is_empty() {
        if map.contains_key(&key) {
            return false;
        }
        map.insert(key, value);
        return true;
    }
    if !map.contains_key(&key) {
        map.insert(key.clone(), Value::Mapping(Mapping::new()));
    }
    let created = map.get(&key).is_some_and(|inner| matches!(inner, Value::Mapping(m) if m.is_empty()));
    let done = map.get_mut(&key).is_some_and(|inner| insert_missing(inner, rest, value));
    if created && !done {
        map.remove(&key);
    }
    done
}

fn hide_secrets(value: &mut Value, segs: &mut Vec<Seg>, rows: &[Row], depth: usize) {
    if depth >= MAX_DEPTH {
        *value = Value::Null;
        return;
    }
    match value {
        Value::Mapping(map) => {
            for (key, inner) in map.iter_mut() {
                segs.push(Seg::Key(key_text(key)));
                hide_secrets(inner, segs, rows, depth + 1);
                segs.pop();
            }
        }
        Value::Sequence(items) => {
            for item in items {
                segs.push(Seg::Index);
                hide_secrets(item, segs, rows, depth + 1);
                segs.pop();
            }
        }
        Value::Null => {}
        Value::String(text) if text.is_empty() => {}
        other => {
            if class_of(rows, segs) == Class::Mask {
                *other = Value::String(MASK.to_owned());
            } else if let Value::String(text) = other {
                *text = oxrtc_core::spec::redact(text);
            }
        }
    }
}

/// Refuses a document that holds [`MASK`] where a credential belongs: what
/// `--print-config` printed and somebody fed back. Starting with the three
/// characters as a password would be an API that nobody can open.
pub fn refuse_masks(tree: &Value) -> Result<(), ConfigError> {
    let rows = secret_rows();
    let mut found = Vec::new();
    look_for_masks(tree, &mut Vec::new(), &rows, &mut found, 0);
    match found.first() {
        None => Ok(()),
        Some(path) => Err(ConfigError::Invalid(format!(
            "{path}: holds {MASK}, the mask that --print-config writes for a secret, not a credential"
        ))),
    }
}

fn look_for_masks(value: &Value, segs: &mut Vec<Seg>, rows: &[Row], found: &mut Vec<String>, depth: usize) {
    if depth >= MAX_DEPTH || found.len() >= 8 {
        return;
    }
    match value {
        Value::Mapping(map) => {
            for (key, inner) in map {
                segs.push(Seg::Key(key_text(key)));
                look_for_masks(inner, segs, rows, found, depth + 1);
                segs.pop();
            }
        }
        Value::Sequence(items) => {
            for item in items {
                segs.push(Seg::Index);
                look_for_masks(item, segs, rows, found, depth + 1);
                segs.pop();
            }
        }
        Value::String(text) => {
            let masked = if is_url_value(rows, segs) {
                text.contains("://***@") || text.contains(":***@")
            } else {
                text == MASK
                    && class_of(rows, segs) == Class::Mask
                    && !matches!(segs.first(), Some(Seg::Key(k)) if k == "env")
            };
            if masked {
                found.push(dotted(segs));
            }
        }
        _ => {}
    }
}

/// The path of `segs` as the parser words it (`webrtc.ice_servers[].credential`).
fn dotted(segs: &[Seg]) -> String {
    let mut out = String::new();
    for seg in segs {
        match seg {
            Seg::Key(key) => {
                if !out.is_empty() {
                    out.push('.');
                }
                out.push_str(&plain(key));
            }
            Seg::Index => out.push_str("[]"),
        }
    }
    out
}

#[cfg(test)]
#[path = "print_tests.rs"]
mod tests;
