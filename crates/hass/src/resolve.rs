//! Name resolution: a key typed after `hass:` to the camera of Home Assistant's
//! files it names, and the options of the `hass:` source carried to the
//! address it resolves to.
//!
//! Keys, in this order, each tried exactly and then ignoring case: the config
//! entry's title (go2rtc's only key), the entity id (`camera.front_door`), the
//! names (the operator's own name for the entity, the integration's name, the
//! device's name), the integration's unique id, the entry id. A key that names
//! two different cameras at one rung is refused, naming both: go2rtc 1.9.15
//! keeps whichever entry it read last.

use std::collections::HashMap;

use oxrtc_core::{SourceSpec, SpecError};

use crate::files::{Candidate, Kind};
use crate::seam::{Found, Resolution};

/// Keys kept in one table (names are cut, not the table: a bigger home
/// resolves what fits and says so once).
pub const MAX_KEYS: usize = 16_384;
/// The longest key looked up: a longer one names nothing.
pub const MAX_KEY_CHARS: usize = 256;
/// Near names offered when a key matches nothing.
pub const MAX_NEAR: usize = 5;
/// Longest text compared for a near name.
const NEAR_CHARS: usize = 64;

/// The rungs of the key order.
const RUNGS: usize = 5;

type Rung = HashMap<String, Vec<usize>>;

/// The keys of one reading of the files.
#[derive(Debug, Default)]
pub struct Table {
    candidates: Vec<Candidate>,
    exact: [Rung; RUNGS],
    folded: [Rung; RUNGS],
    keys: usize,
    /// Keys left out because the table was full.
    pub dropped: usize,
}

impl Table {
    /// The table of `candidates`, in file order.
    pub fn build(candidates: Vec<Candidate>) -> Self {
        let mut table = Self { candidates, ..Self::default() };
        let mut entries: Vec<(usize, usize, String)> = Vec::new();
        for (at, candidate) in table.candidates.iter().enumerate() {
            entries.push((0, at, candidate.title.clone()));
            let live = candidate.entities.iter().filter(|entity| !entity.disabled);
            for entity in live {
                entries.push((1, at, entity.entity_id.clone()));
                entries.extend(entity.name.iter().map(|n| (2, at, n.clone())));
                entries.extend(entity.original_name.iter().map(|n| (2, at, n.clone())));
                entries.extend(entity.unique_id.iter().map(|n| (3, at, n.clone())));
            }
            entries.extend(candidate.device_name.iter().map(|n| (2, at, n.clone())));
            entries.push((4, at, candidate.entry_id.clone()));
        }
        for (rung, at, key) in entries {
            table.insert(rung, at, &key);
        }
        table
    }

    /// How many cameras the table holds.
    pub fn len(&self) -> usize {
        self.candidates.len()
    }

    /// Whether the table holds no camera.
    pub fn is_empty(&self) -> bool {
        self.candidates.is_empty()
    }

    fn insert(&mut self, rung: usize, at: usize, key: &str) {
        let key = key.trim();
        if key.is_empty() || key.chars().count() > MAX_KEY_CHARS {
            return;
        }
        let folded = key.to_lowercase();
        let (Some(exact), Some(fold)) = (self.exact.get_mut(rung), self.folded.get_mut(rung)) else { return };
        for (map, text) in [(exact, key), (fold, folded.as_str())] {
            if self.keys >= MAX_KEYS && !map.contains_key(text) {
                self.dropped += 1;
                continue;
            }
            let hits = match map.get_mut(text) {
                Some(hits) => hits,
                None => {
                    self.keys += 1;
                    map.entry(text.to_owned()).or_default()
                }
            };
            if !hits.contains(&at) {
                hits.push(at);
            }
        }
    }

    /// The camera `key` names.
    pub fn lookup(&self, key: &str) -> Resolution {
        let key = key.trim();
        if key.is_empty() || key.chars().count() > MAX_KEY_CHARS {
            return Resolution::NotFound { near: Vec::new() };
        }
        if let Some(hits) = self.exact.iter().find_map(|rung| rung.get(key)) {
            return self.decide(hits);
        }
        let folded = key.to_lowercase();
        if let Some(hits) = self.folded.iter().find_map(|rung| rung.get(&folded)) {
            return self.decide(hits);
        }
        Resolution::NotFound { near: self.near(&folded) }
    }

    fn decide(&self, hits: &[usize]) -> Resolution {
        let found: Vec<&Candidate> = hits.iter().filter_map(|at| self.candidates.get(*at)).collect();
        match found.as_slice() {
            [] => Resolution::NotFound { near: Vec::new() },
            [one] => resolution(one),
            many => Resolution::Ambiguous(ambiguity(many)),
        }
    }

    /// The names closest to `folded`, nearest first, at most [`MAX_NEAR`].
    fn near(&self, folded: &str) -> Vec<String> {
        let limit = (folded.chars().count() / 3).clamp(2, 6);
        let mut scored: Vec<(usize, String)> = Vec::new();
        for candidate in &self.candidates {
            let names = std::iter::once(&candidate.title)
                .chain(candidate.entities.iter().filter(|e| !e.disabled).map(|e| &e.entity_id))
                .chain(candidate.entities.iter().filter_map(|e| e.name.as_ref()))
                .chain(candidate.device_name.iter());
            for name in names {
                let lower = name.to_lowercase();
                let score = if lower.contains(folded) || (folded.len() >= 3 && folded.contains(lower.as_str())) {
                    Some(0)
                } else {
                    edit_distance(&lower, folded, limit)
                };
                if let Some(score) = score
                    && !scored.iter().any(|(_, seen)| seen == name)
                {
                    scored.push((score, name.clone()));
                }
            }
        }
        scored.sort();
        scored.into_iter().take(MAX_NEAR).map(|(_, name)| name).collect()
    }
}

fn resolution(candidate: &Candidate) -> Resolution {
    let entity_id = candidate.entities.iter().find(|e| !e.disabled).map(|e| e.entity_id.clone());
    match &candidate.kind {
        Kind::Static { spec, shape } => {
            Resolution::Found(Found { spec: spec.clone(), shape: *shape, title: candidate.title.clone(), entity_id })
        }
        Kind::NeedsLive(reason) => Resolution::NeedsLive { entity_id, reason: reason.clone() },
        Kind::Unsupported(reason) => Resolution::Unsupported(reason.clone()),
    }
}

/// `camera.a (Hall) and camera.b (Hall); use the entity id`.
fn ambiguity(many: &[&Candidate]) -> String {
    let mut shown: Vec<String> = Vec::new();
    let mut by_entity = true;
    for candidate in many.iter().take(4) {
        match candidate.entities.iter().find(|e| !e.disabled) {
            Some(entity) => shown.push(format!("{} ({})", entity.entity_id, candidate.title)),
            None => {
                by_entity = false;
                shown.push(format!("entry {} ({})", candidate.entry_id, candidate.title));
            }
        }
    }
    let more = many.len().saturating_sub(shown.len());
    let last = shown.pop().unwrap_or_default();
    let list = if shown.is_empty() { last } else { format!("{} and {last}", shown.join(", ")) };
    let tail = if more > 0 { format!(" and {more} more") } else { String::new() };
    let advice = if by_entity { "use the entity id" } else { "use the entry id" };
    format!("ambiguous: {list}{tail}; {advice}")
}

/// The Levenshtein distance of `a` and `b` (their first [`NEAR_CHARS`]
/// characters), or `None` past `limit`.
fn edit_distance(a: &str, b: &str, limit: usize) -> Option<usize> {
    let a: Vec<char> = a.chars().take(NEAR_CHARS).collect();
    let b: Vec<char> = b.chars().take(NEAR_CHARS).collect();
    if a.len().abs_diff(b.len()) > limit {
        return None;
    }
    let mut previous: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut row = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            let substitute = previous.get(j).copied().unwrap_or(0) + usize::from(ca != cb);
            let delete = previous.get(j + 1).copied().unwrap_or(0) + 1;
            let insert = row.last().copied().unwrap_or(0) + 1;
            row.push(substitute.min(delete).min(insert));
        }
        previous = row;
    }
    previous.last().copied().filter(|d| *d <= limit)
}

/// Options of a `hass:` source that are Home Assistant's own: they choose the
/// way to the camera and are not carried to its address.
const OWN_OPTIONS: [&str; 5] = ["mode", "live", "static", "tls", "insecure"];

/// The options of `spec` the resolved address takes (`hass:Hall#timeout=20`
/// reaches the camera's source, `#interval` its snapshot rate), in order.
pub fn carried(spec: &SourceSpec) -> Vec<(String, String)> {
    spec.fragments()
        .filter(|(key, _)| !OWN_OPTIONS.contains(key))
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
        .collect()
}

/// `address` with `extra` options added; an option the operator typed on the
/// `hass:` source replaces the file's own of that name.
pub fn with_options(address: &SourceSpec, extra: &[(String, String)]) -> Result<SourceSpec, SpecError> {
    if extra.is_empty() {
        return Ok(address.clone());
    }
    let mut text = address.base().to_owned();
    let option = |key: &str, value: &str| {
        if value.is_empty() { format!("#{key}") } else { format!("#{key}={value}") }
    };
    for (key, value) in address.fragments().filter(|(key, _)| !extra.iter().any(|(own, _)| own == key)) {
        text.push_str(&option(key, value));
    }
    for (key, value) in extra {
        text.push_str(&option(key, value));
    }
    SourceSpec::parse(&text)
}

#[cfg(test)]
#[path = "resolve_tests.rs"]
mod tests;
