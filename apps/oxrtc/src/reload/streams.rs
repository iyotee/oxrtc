//! `streams:`, the first [`super::Component`] (PLAN-F22-CONFIG.md 4.4,
//! F22RL1 WHAT (3)): the delta is FILE to FILE, never running to file. A
//! name added or whose sources changed since the file this component last
//! committed against is upserted (the same [`Hub::upsert`] `PUT
//! /api/streams` calls: a stream the API changed since keeps the API's
//! value, because upserting the unchanged file entry over it is a no-op -
//! `Hub::upsert`'s own doc comment, "the same entry again changes
//! nothing"); a name gone from the file, that the file held before, is
//! removed; a name the API added and the file never held is never touched,
//! because it is in neither side of the comparison.

use std::collections::BTreeMap;

use oxrtc_core::Hub;
use std::sync::Arc;

use super::{Change, Component, Prepared};

/// The delta applier for `streams:`.
pub(crate) struct StreamsComponent {
    hub: Arc<Hub>,
}

impl StreamsComponent {
    pub(crate) fn new(hub: Arc<Hub>) -> Self {
        Self { hub }
    }
}

/// One name's prepared change: upserted with these sources, or removed.
enum Entry {
    Upsert(String, Vec<String>),
    Remove(String),
}

/// What [`StreamsComponent::prepare`] built: every name whose entry moved,
/// each already [`SourceSpec`](oxrtc_core::SourceSpec)-valid because
/// [`Hub::upsert`] parses and refuses before this ever committed anything -
/// wait, `Hub::upsert` itself does the validating *and* the committing in
/// one call, so "prepare" here can only ask it to validate through a dry
/// run... no: [`Hub::upsert`] has no separate validate step. This keeps the
/// upserts as data until `commit`, so that one name's refusal (a bad
/// source, a limit) never stops the others from committing (F22RL1's
/// "each upsert's refusal is that stream's failure and the others go on" -
/// 4.4's `Component` contract, applied *inside* one component).
struct PreparedStreams {
    hub: Arc<Hub>,
    entries: Vec<Entry>,
}

impl Prepared for PreparedStreams {
    fn commit(self: Box<Self>) {
        for entry in self.entries {
            match entry {
                Entry::Upsert(name, sources) => {
                    if let Err(error) = self.hub.upsert(&name, &sources) {
                        let reason = oxrtc_core::spec::redact(&error.to_string());
                        tracing::warn!(stream = %name, "reload: streams: refused: {reason}");
                    }
                }
                Entry::Remove(name) => {
                    self.hub.remove(&name);
                }
            }
        }
    }
}

impl Component for StreamsComponent {
    fn name(&self) -> &'static str {
        "streams"
    }

    fn prefixes(&self) -> &'static [&'static str] {
        &["streams"]
    }

    /// Never refuses by itself (one name's refusal is logged at `commit`,
    /// not reported as the component's own failure: it is not transactional
    /// across names, go2rtc's and MediaMTX's own `PUT` behaves the same
    /// way). Kept fallible for the [`Component`] contract other lanes
    /// register fallible appliers against (`F10`'s publish diff, `F19`'s
    /// recording manager).
    fn prepare(&self, change: &Change) -> Result<Box<dyn Prepared>, String> {
        let old: BTreeMap<&str, &[String]> =
            change.old.streams.iter().map(|(name, sources)| (name.as_str(), sources.as_slice())).collect();
        let new: BTreeMap<&str, &[String]> =
            change.new.streams.iter().map(|(name, sources)| (name.as_str(), sources.as_slice())).collect();
        let mut entries = Vec::new();
        for (name, sources) in &new {
            if old.get(name) != Some(sources) {
                entries.push(Entry::Upsert((*name).to_string(), sources.to_vec()));
            }
        }
        for name in old.keys() {
            if !new.contains_key(name) {
                entries.push(Entry::Remove((*name).to_string()));
            }
        }
        Ok(Box::new(PreparedStreams { hub: self.hub.clone(), entries }))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use oxrtc_api::config::Config;
    use oxrtc_core::Hub;

    use super::*;

    fn config(streams: &[(&str, &[&str])]) -> Arc<Config> {
        let mut config = Config::default();
        config.streams =
            streams.iter().map(|(n, s)| ((*n).to_string(), s.iter().map(|s| (*s).to_string()).collect())).collect();
        Arc::new(config)
    }

    #[test]
    fn a_name_added_is_upserted_a_name_gone_is_removed_an_unchanged_one_is_left() {
        let hub = Hub::new(Default::default(), Default::default());
        hub.upsert("kept", &["rtsp://a"]).unwrap();
        hub.upsert("goes-away", &["rtsp://b"]).unwrap();
        let component = StreamsComponent::new(hub.clone());
        let old = config(&[("kept", &["rtsp://a"]), ("goes-away", &["rtsp://b"])]);
        let new = config(&[("kept", &["rtsp://a"]), ("added", &["rtsp://c"])]);
        let change = Change { keys: vec!["streams".into()], old, new };
        component.prepare(&change).unwrap().commit();
        assert!(hub.get("kept").is_some());
        assert!(hub.get("added").is_some());
        assert!(hub.get("goes-away").is_none());
    }

    #[test]
    fn a_stream_the_api_added_and_the_file_never_held_is_never_touched() {
        let hub = Hub::new(Default::default(), Default::default());
        hub.upsert("api-only", &["rtsp://a"]).unwrap();
        let component = StreamsComponent::new(hub.clone());
        // Neither side of the file-to-file delta ever names "api-only".
        let old = config(&[]);
        let new = config(&[("from-file", &["rtsp://b"])]);
        let change = Change { keys: vec!["streams".into()], old, new };
        component.prepare(&change).unwrap().commit();
        assert!(hub.get("api-only").is_some(), "never named by either side of the delta");
        assert!(hub.get("from-file").is_some());
    }

    #[test]
    fn upserting_the_same_sources_again_is_a_no_op() {
        let hub = Hub::new(Default::default(), Default::default());
        let stream = hub.upsert("garden", &["rtsp://a"]).unwrap();
        let component = StreamsComponent::new(hub.clone());
        let old = config(&[]);
        let new = config(&[("garden", &["rtsp://a"])]);
        component.prepare(&Change { keys: vec!["streams".into()], old, new }).unwrap().commit();
        assert!(Arc::ptr_eq(&stream, &hub.get("garden").unwrap()), "the same entry again changes nothing");
    }
}
