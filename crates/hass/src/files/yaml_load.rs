//! `configuration.yaml`, read for its `camera:` platforms and nothing else.
//!
//! The tags Home Assistant defines are resolved here, by this code, and only
//! these: `!secret` (from `secrets.yaml`, looked for beside the file that names
//! it and then in each directory above, up to the root), `!include`,
//! `!include_dir_list`, `!include_dir_merge_list`, `!include_dir_named` and
//! `!include_dir_merge_named`. `!env_var` is ignored with a note: it would
//! read the environment of the server. Every other tag is ignored too.
//! `packages:` and every other key of the root file are never read.
//!
//! The bounds: 64 files in all (the secrets files included), include depth 4,
//! 4 MiB a file ([`super::yaml_set`]), a budget of nodes and text for the whole
//! read ([`super::yaml_node`]), 4096 cameras, every path inside the root. The
//! values of `secrets.yaml` are never put in a note, an error or a log: a note
//! names the key.

use std::collections::HashMap;

use serde_json::{Map, Value};

use super::yaml_node::{Budget, Keep, Node, ParseError, parse};
use super::yaml_set::{FileSet, SetError, Stamp, join, parent};

/// The root file.
pub const ROOT_FILE: &str = "configuration.yaml";
/// The file `!secret` reads.
pub const SECRETS_FILE: &str = "secrets.yaml";
/// Files opened by one read, the root and the secrets files included.
pub const MAX_FILES: usize = 64;
/// How deep `!include` may nest.
pub const MAX_INCLUDE_DEPTH: usize = 4;
/// Cameras kept.
pub const MAX_YAML_CAMERAS: usize = 4096;
/// The longest secret kept.
const MAX_SECRET_BYTES: usize = 8192;
/// Notes kept (the rest is counted in the last).
const MAX_NOTES: usize = 32;
/// How deep a directory include walks.
const MAX_DIR_DEPTH: usize = 8;

/// One `camera:` platform entry, its tags resolved.
#[derive(Clone, PartialEq)]
pub struct RawCamera {
    /// The `platform:` value (`ffmpeg`, `generic`...).
    pub platform: String,
    /// The rest of the entry. May hold a password: never printed.
    pub config: Map<String, Value>,
}

impl std::fmt::Debug for RawCamera {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RawCamera").field("platform", &self.platform).field("keys", &self.config.len()).finish()
    }
}

/// A path looked at, and its stamp when it was there.
pub type Watched = (String, Option<Stamp>);

/// What one read found.
#[derive(Debug, Default)]
pub struct YamlRead {
    /// The cameras, in file order.
    pub cameras: Vec<RawCamera>,
    /// Every path looked at, with its stamp when it existed: a change of one
    /// is a reason to read again.
    pub watched: Vec<Watched>,
    /// What was left out and why, one line each, none holding a secret.
    pub notes: Vec<String>,
}

/// Why nothing could be read: a stable condition (a file Home Assistant would
/// refuse as well), told with the file.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LoadError {
    /// A file is not valid YAML.
    #[error("{file}: {why}")]
    Parse {
        /// The file, as a path from the root.
        file: String,
        /// What is wrong with it.
        why: ParseError,
    },
    /// The root file cannot be read.
    #[error("{ROOT_FILE}: {0}")]
    Root(SetError),
}

/// The cameras of `set`'s `configuration.yaml`.
pub fn read(set: &dyn FileSet) -> Result<YamlRead, LoadError> {
    read_watching(set).0
}

/// [`read`], and with it every path looked at whether the read worked or not
/// (a file that does not parse is what the operator is about to fix: its
/// change is what to read again for).
pub fn read_watching(set: &dyn FileSet) -> (Result<YamlRead, LoadError>, Vec<Watched>) {
    let mut loader = Loader::new(set);
    let outcome = loader.cameras();
    match outcome {
        Ok(found) => {
            let read = loader.finish(found);
            let watched = read.watched.clone();
            (Ok(read), watched)
        }
        Err(error) => (Err(error), std::mem::take(&mut loader.watched)),
    }
}

struct Loader<'a> {
    set: &'a dyn FileSet,
    budget: Budget,
    files: usize,
    watched: Vec<(String, Option<Stamp>)>,
    notes: Vec<String>,
    unnoted: usize,
    secrets: HashMap<String, Option<HashMap<String, String>>>,
    root_error: Option<SetError>,
}

impl<'a> Loader<'a> {
    fn new(set: &'a dyn FileSet) -> Self {
        Self {
            set,
            budget: Budget::new(),
            files: 0,
            watched: Vec::new(),
            notes: Vec::new(),
            unnoted: 0,
            secrets: HashMap::new(),
            root_error: None,
        }
    }

    /// The `camera:` entries of the root file, tags resolved.
    fn cameras(&mut self) -> Result<Vec<RawCamera>, LoadError> {
        let Some(root) = self.document(ROOT_FILE, Keep::Cameras)? else {
            return match self.root_error {
                Some(SetError::NotFound) | None => Ok(Vec::new()),
                Some(error) => Err(LoadError::Root(error)),
            };
        };
        let mut found = Vec::new();
        if let Node::Map(items) = root {
            for (_, value) in items {
                let resolved = self.resolve(value, "", 0)?;
                collect(&resolved, &mut found);
            }
        }
        Ok(found)
    }

    fn finish(mut self, cameras: Vec<RawCamera>) -> YamlRead {
        if self.unnoted > 0 {
            self.notes.push(format!("{} more notes not shown", self.unnoted));
        }
        let mut cameras = cameras;
        if cameras.len() > MAX_YAML_CAMERAS {
            cameras.truncate(MAX_YAML_CAMERAS);
            self.notes.push(format!("more than {MAX_YAML_CAMERAS} YAML cameras: the rest is left out"));
        }
        YamlRead { cameras, watched: self.watched, notes: self.notes }
    }

    fn note(&mut self, text: String) {
        if self.notes.len() < MAX_NOTES {
            self.notes.push(text);
        } else {
            self.unnoted += 1;
        }
    }

    /// The document at `path`; none, with a note, when it cannot be had.
    fn document(&mut self, path: &str, keep: Keep) -> Result<Option<Node>, LoadError> {
        if self.files >= MAX_FILES {
            self.note(format!("{path}: not read, {MAX_FILES} files are already open"));
            return Ok(None);
        }
        self.files += 1;
        let (bytes, stamp) = match self.set.read(path) {
            Ok(read) => read,
            Err(error) => {
                self.watched.push((path.to_owned(), None));
                if path == ROOT_FILE {
                    self.root_error = Some(error);
                } else {
                    self.note(format!("{}: {error}", tidy(path)));
                }
                return Ok(None);
            }
        };
        self.watched.push((path.to_owned(), Some(stamp)));
        match parse(&bytes, &self.budget, keep) {
            Ok(node) => Ok(Some(node)),
            Err(why) => Err(LoadError::Parse { file: tidy(path), why }),
        }
    }

    /// `node` with its tags resolved; `dir` is where the file it came from lives.
    fn resolve(&mut self, node: Node, dir: &str, depth: usize) -> Result<Node, LoadError> {
        Ok(match node {
            Node::Seq(items) => {
                Node::Seq(items.into_iter().map(|item| self.resolve(item, dir, depth)).collect::<Result<_, _>>()?)
            }
            Node::Map(items) => Node::Map(
                items.into_iter().map(|(key, value)| Ok((key, self.resolve(value, dir, depth)?))).collect::<Result<
                    _,
                    LoadError,
                >>(
                )?,
            ),
            Node::Tag(tag, inner) => self.tag(&tag, *inner, dir, depth)?,
            other => other,
        })
    }

    fn tag(&mut self, tag: &str, inner: Node, dir: &str, depth: usize) -> Result<Node, LoadError> {
        let argument = inner.text();
        match (tag, argument) {
            ("secret", Some(key)) => Ok(self.secret(&key, dir)),
            ("env_var", _) => {
                self.note("!env_var is ignored: the environment of the server is never read".to_owned());
                Ok(Node::Null)
            }
            (
                "include"
                | "include_dir_list"
                | "include_dir_merge_list"
                | "include_dir_named"
                | "include_dir_merge_named",
                Some(target),
            ) => {
                if depth >= MAX_INCLUDE_DEPTH {
                    self.note(format!("!{tag} {}: includes nest more than {MAX_INCLUDE_DEPTH} deep", tidy(&target)));
                    return Ok(Node::Null);
                }
                let Some(path) = join(dir, &target) else {
                    self.note(format!("!{tag} {}: leaves the configuration directory", tidy(&target)));
                    return Ok(Node::Null);
                };
                if tag == "include" {
                    return self.include_file(&path, depth);
                }
                self.include_dir(tag, &path, depth)
            }
            _ => {
                self.note(format!("the tag !{} is not read", tidy(tag)));
                Ok(Node::Null)
            }
        }
    }

    fn include_file(&mut self, path: &str, depth: usize) -> Result<Node, LoadError> {
        match self.document(path, Keep::All)? {
            Some(node) => self.resolve(node, parent(path), depth + 1),
            None => Ok(Node::Null),
        }
    }

    fn include_dir(&mut self, tag: &str, path: &str, depth: usize) -> Result<Node, LoadError> {
        let mut files = Vec::new();
        self.walk(path, 0, &mut files);
        let mut list = Vec::new();
        let mut named: Vec<(String, Node)> = Vec::new();
        for file in files {
            let Some(node) = self.document(&file, Keep::All)? else { continue };
            let node = self.resolve(node, parent(&file), depth + 1)?;
            match tag {
                "include_dir_list" => list.push(node),
                "include_dir_merge_list" => {
                    if let Node::Seq(items) = node {
                        list.extend(items);
                    }
                }
                "include_dir_named" => {
                    let name = file.rsplit('/').next().unwrap_or(&file);
                    let stem = name.strip_suffix(".yaml").unwrap_or(name).to_owned();
                    replace(&mut named, stem, node);
                }
                _ => {
                    if let Node::Map(items) = node {
                        for (key, value) in items {
                            replace(&mut named, key, value);
                        }
                    }
                }
            }
        }
        Ok(if tag.ends_with("list") { Node::Seq(list) } else { Node::Map(named) })
    }

    /// The `*.yaml` files below `path`, as Home Assistant finds them: a
    /// directory's own files in name order, then its directories; names that
    /// start with a dot and `secrets.yaml` are left out.
    fn walk(&mut self, path: &str, level: usize, out: &mut Vec<String>) {
        let entries = match self.set.list(path) {
            Ok((entries, stamp)) => {
                self.watched.push((path.to_owned(), Some(stamp)));
                entries
            }
            Err(error) => {
                self.watched.push((path.to_owned(), None));
                self.note(format!("{}: {error}", tidy(path)));
                return;
            }
        };
        let child = |name: &str| if path.is_empty() { name.to_owned() } else { format!("{path}/{name}") };
        for entry in entries.iter().filter(|e| !e.is_dir && !e.name.starts_with('.')) {
            if entry.name.ends_with(".yaml") && entry.name != SECRETS_FILE && out.len() < MAX_FILES {
                out.push(child(&entry.name));
            }
        }
        if level >= MAX_DIR_DEPTH {
            return;
        }
        for entry in entries.iter().filter(|e| e.is_dir && !e.name.starts_with('.')) {
            self.walk(&child(&entry.name), level + 1, out);
        }
    }

    /// The value of the secret `key` as seen from `dir`.
    fn secret(&mut self, key: &str, dir: &str) -> Node {
        let mut at = dir.to_owned();
        loop {
            if let Some(path) = join(&at, SECRETS_FILE)
                && let Some(value) = self.secrets_of(&path).and_then(|map| map.get(key)).cloned()
                && self.budget.charge(1, value.len())
            {
                return Node::Scalar(Value::String(value));
            }
            if at.is_empty() {
                break;
            }
            at = parent(&at).to_owned();
        }
        self.note(format!("!secret {}: not defined in any {SECRETS_FILE}", tidy(key)));
        Node::Null
    }

    fn secrets_of(&mut self, path: &str) -> Option<&HashMap<String, String>> {
        if !self.secrets.contains_key(path) {
            let map = self.load_secrets(path);
            self.secrets.insert(path.to_owned(), map);
        }
        self.secrets.get(path).and_then(Option::as_ref)
    }

    fn load_secrets(&mut self, path: &str) -> Option<HashMap<String, String>> {
        // A secrets file that cannot be parsed is no secrets: the note says so
        // and the rest of the read goes on (the error would name no secret).
        let node = match self.document(path, Keep::All) {
            Ok(Some(node)) => node,
            Ok(None) => return None,
            Err(error) => {
                self.note(error.to_string());
                return None;
            }
        };
        let Node::Map(items) = node else { return None };
        Some(
            items
                .into_iter()
                .filter_map(|(key, value)| value.text().filter(|text| text.len() <= MAX_SECRET_BYTES).map(|t| (key, t)))
                .collect(),
        )
    }
}

fn replace(items: &mut Vec<(String, Node)>, key: String, value: Node) {
    match items.iter_mut().find(|(k, _)| *k == key) {
        Some(slot) => slot.1 = value,
        None => items.push((key, value)),
    }
}

/// A name from a file or a path as the operator wrote it, fit for a note.
fn tidy(text: &str) -> String {
    text.chars().filter(|ch| !ch.is_control()).take(120).collect()
}

/// The platform entries in `node`: a sequence of mappings, or one mapping,
/// each with a `platform`.
fn collect(node: &Node, out: &mut Vec<RawCamera>) {
    match node {
        Node::Seq(items) => items.iter().for_each(|item| collect(item, out)),
        Node::Map(_) => {
            let Some(platform) = node.get("platform").and_then(Node::text) else { return };
            if let Node::Map(items) = node {
                let mut config = Map::new();
                for (key, value) in items.iter().filter(|(key, _)| key != "platform") {
                    config.insert(key.clone(), to_json(value));
                }
                if out.len() <= MAX_YAML_CAMERAS {
                    out.push(RawCamera { platform: platform.trim().to_ascii_lowercase(), config });
                }
            }
        }
        _ => {}
    }
}

fn to_json(node: &Node) -> Value {
    match node {
        Node::Scalar(value) => value.clone(),
        Node::Seq(items) => Value::Array(items.iter().map(to_json).collect()),
        Node::Map(items) => Value::Object(items.iter().map(|(k, v)| (k.clone(), to_json(v))).collect()),
        Node::Null | Node::Tag(..) => Value::Null,
    }
}

#[cfg(test)]
#[path = "yaml_load_tests.rs"]
mod tests;
