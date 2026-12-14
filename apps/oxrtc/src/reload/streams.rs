//! `streams:`, the first [`super::Component`] (PLAN-F22-CONFIG.md 4.4, F22RL1
//! WHAT (3)). The delta is FILE to FILE, never running to file:
//!
//! - a name new in the file is upserted, and so is a name whose sources
//!   changed (the same [`Hub::upsert`] `PUT /api/streams` calls: one source
//!   of truth; the stream's consumers go on with the new sources from their
//!   next keyframe);
//! - a name gone from the file that the file held before is removed;
//! - a stream the API added and the file never held is in neither side of the
//!   comparison, so it is never touched; a stream the API replaced is not put
//!   back unless the file's own entry changed;
//! - one stream's refusal (a source no driver takes, a limit, a cycle) is that
//!   stream's failure: the others go on, and the refused one is asked again at
//!   the next reload.

use std::collections::BTreeMap;
use std::sync::Arc;

use oxrtc_api::config::Config;
use oxrtc_api::config::key_paths::child;
use oxrtc_core::{Hub, SourceSpec, hub::validate_name, spec::redact};

use super::{Applied, Change, Component, Prepared, Refusal};

/// The delta applier for `streams:`.
pub struct StreamsComponent {
    hub: Arc<Hub>,
}

impl StreamsComponent {
    /// An applier that changes `hub`'s streams.
    pub fn new(hub: Arc<Hub>) -> Self {
        Self { hub }
    }
}

/// One name's change.
enum Entry {
    Upsert(String, Vec<String>),
    Remove(String),
}

struct PreparedStreams {
    hub: Arc<Hub>,
    entries: Vec<Entry>,
    /// Refused before anything was built (a bad name or source), by stream
    /// name: reported at commit with the others.
    refused: Vec<(String, Refusal)>,
    new: Arc<Config>,
    old: Arc<Config>,
}

impl PreparedStreams {
    /// The configuration the component is at once the refused names stayed
    /// where they were: so that the next reload sees them as moved again.
    fn baseline(&self, refused: &[(String, Refusal)]) -> Option<Arc<Config>> {
        if refused.is_empty() {
            return None;
        }
        let mut config = (*self.new).clone();
        for (name, _) in refused {
            config.streams.retain(|(n, _)| n != name);
            if let Some(entry) = self.old.streams.iter().find(|(n, _)| n == name) {
                config.streams.push(entry.clone());
            }
        }
        Some(Arc::new(config))
    }
}

impl Prepared for PreparedStreams {
    fn commit(self: Box<Self>) -> Applied {
        let mut refused = self.refused.clone();
        // Removals first: a name freed by this reload cannot make another
        // one's aliases cycle.
        for entry in self.entries.iter().filter(|e| matches!(e, Entry::Remove(_))) {
            if let Entry::Remove(name) = entry {
                self.hub.remove(name);
            }
        }
        for entry in &self.entries {
            if let Entry::Upsert(name, sources) = entry
                && let Err(error) = self.hub.upsert(name, sources)
            {
                let error = redact(&error.to_string());
                tracing::warn!(stream = %name, "reload: streams: refused: {error}");
                refused.push((name.clone(), Refusal { key: child("streams", name), error }));
            }
        }
        let baseline = self.baseline(&refused);
        Applied { refused: refused.into_iter().map(|(_, refusal)| refusal).collect(), baseline }
    }
}

fn by_name(config: &Config) -> BTreeMap<&str, &[String]> {
    config.streams.iter().map(|(name, sources)| (name.as_str(), sources.as_slice())).collect()
}

impl Component for StreamsComponent {
    fn name(&self) -> &'static str {
        "streams"
    }

    fn prefixes(&self) -> &'static [&'static str] {
        &["streams"]
    }

    /// Never fails as a whole: a stream that cannot be built is its own
    /// refusal, listed at commit (or here, for a bad name or source that no
    /// driver need be asked about), and the others take effect.
    fn prepare(&self, change: &Change) -> Result<Box<dyn Prepared>, String> {
        let (old, new) = (by_name(&change.old), by_name(&change.new));
        let mut entries = Vec::new();
        let mut refused = Vec::new();
        for (name, sources) in &new {
            if old.get(name) == Some(sources) {
                continue;
            }
            let bad = validate_name(name).err().map(|e| e.to_string()).or_else(|| {
                sources
                    .iter()
                    .enumerate()
                    .find_map(|(i, raw)| SourceSpec::parse(raw).err().map(|e| redact(&format!("source {i}: {e}"))))
            });
            match bad {
                Some(error) => refused.push(((*name).to_owned(), Refusal { key: child("streams", name), error })),
                None => entries.push(Entry::Upsert((*name).to_owned(), sources.to_vec())),
            }
        }
        for name in old.keys().filter(|name| !new.contains_key(*name)) {
            entries.push(Entry::Remove((*name).to_owned()));
        }
        Ok(Box::new(PreparedStreams {
            hub: self.hub.clone(),
            entries,
            refused,
            new: change.new.clone(),
            old: change.old.clone(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use oxrtc_core::Drivers;

    use super::*;

    fn config(streams: &[(&str, &[&str])]) -> Arc<Config> {
        let streams =
            streams.iter().map(|(n, s)| ((*n).to_owned(), s.iter().map(|s| (*s).to_owned()).collect())).collect();
        Arc::new(Config { streams, ..Config::default() })
    }

    fn apply(component: &StreamsComponent, old: &Arc<Config>, new: &Arc<Config>) -> Applied {
        let change = Change { keys: vec!["streams".into()], old: old.clone(), new: new.clone() };
        component.prepare(&change).expect("never fails as a whole").commit()
    }

    fn sources_of(hub: &Hub, name: &str) -> Vec<String> {
        hub.get(name).map(|s| s.specs().map(|spec| spec.to_string()).collect()).unwrap_or_default()
    }

    #[tokio::test]
    async fn a_name_added_is_upserted_a_name_gone_removed_an_unchanged_one_left() {
        let hub = Hub::new(Drivers::default(), Default::default());
        let kept = hub.upsert("kept", &["publisher:"]).expect("kept");
        hub.upsert("goes-away", &["stream:kept"]).expect("goes-away");
        let component = StreamsComponent::new(hub.clone());
        let old = config(&[("kept", &["publisher:"]), ("goes-away", &["stream:kept"])]);
        let new = config(&[("kept", &["publisher:"]), ("added", &["stream:kept"])]);
        let done = apply(&component, &old, &new);
        assert!(done.refused.is_empty() && done.baseline.is_none());
        assert!(Arc::ptr_eq(&kept, &hub.get("kept").expect("still there")), "an unchanged entry is not rebuilt");
        assert!(hub.get("added").is_some());
        assert!(hub.get("goes-away").is_none());
    }

    #[tokio::test]
    async fn a_stream_the_api_added_and_the_file_never_held_is_never_touched() {
        let hub = Hub::new(Drivers::default(), Default::default());
        hub.upsert("api-only", &["publisher:"]).expect("api-only");
        let component = StreamsComponent::new(hub.clone());
        apply(&component, &config(&[]), &config(&[("from-file", &["publisher:"])]));
        assert!(hub.get("api-only").is_some(), "neither side of the delta names it");
        assert!(hub.get("from-file").is_some());
        apply(&component, &config(&[("from-file", &["publisher:"])]), &config(&[]));
        assert!(hub.get("api-only").is_some());
        assert!(hub.get("from-file").is_none());
    }

    #[tokio::test]
    async fn a_stream_the_api_replaced_is_not_put_back_while_the_files_entry_stands() {
        let hub = Hub::new(Drivers::default(), Default::default());
        hub.upsert("base", &["publisher:"]).expect("base");
        hub.upsert("garden", &["publisher:"]).expect("garden");
        let component = StreamsComponent::new(hub.clone());
        hub.upsert("garden", &["stream:base"]).expect("the API's PUT");
        let file = config(&[("garden", &["publisher:"]), ("porch", &["publisher:"])]);
        apply(&component, &file, &file.clone());
        assert_eq!(sources_of(&hub, "garden"), ["stream:base"]);
        // The file's own entry moving is what puts the file's value in.
        let moved = config(&[("garden", &["stream:porch"]), ("porch", &["publisher:"])]);
        apply(&component, &file, &moved);
        assert_eq!(sources_of(&hub, "garden"), ["stream:porch"]);
    }

    #[tokio::test]
    async fn upserting_the_same_sources_again_is_a_no_op() {
        let hub = Hub::new(Drivers::default(), Default::default());
        let stream = hub.upsert("garden", &["publisher:"]).expect("garden");
        let component = StreamsComponent::new(hub.clone());
        apply(&component, &config(&[]), &config(&[("garden", &["publisher:"])]));
        assert!(Arc::ptr_eq(&stream, &hub.get("garden").expect("garden")), "the same entry again changes nothing");
    }

    #[tokio::test]
    async fn a_refused_stream_is_its_own_failure_and_stays_at_its_old_entry() {
        let hub = Hub::new(Drivers::default(), Default::default());
        let component = StreamsComponent::new(hub.clone());
        let old = config(&[("a", &["publisher:"])]);
        // No driver takes `nope:`; `stream:a2` reads itself; the name is not one.
        let new = config(&[
            ("a", &["nope://x"]),
            ("a2", &["stream:a2"]),
            ("b", &["publisher:"]),
            ("bad name!", &["publisher:"]),
        ]);
        let done = apply(&component, &old, &new);
        let mut keys: Vec<&str> = done.refused.iter().map(|r| r.key.as_str()).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["streams.a", "streams.a2", "streams.bad name!"]);
        assert!(hub.get("b").is_some(), "the others go on");
        let baseline = done.baseline.expect("a refusal leaves the baseline short of the candidate");
        let named = by_name(&baseline);
        assert_eq!(named.get("a"), Some(&["publisher:".to_owned()].as_slice()), "a is still at its old entry");
        assert!(!named.contains_key("bad name!") && !named.contains_key("a2"));
        assert!(named.contains_key("b"));
    }
}
