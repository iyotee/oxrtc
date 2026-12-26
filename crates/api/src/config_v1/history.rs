//! The last configuration changes, in memory (F21G3):
//! `GET /api/v1/config/history`.
//!
//! Each entry keeps who changed what, when, the keys touched and the whole
//! configuration of the stream before and after, sources as they run: that is
//! what a rollback restores, so a password the change did not touch is still
//! there. The listing shows every source redacted; the stored form never
//! leaves this module except into [`super::rollback`]'s apply. Nothing is
//! written to disk: a restart starts an empty history (the file is the record
//! that outlives a run, and `?persist=true` is what writes it).

use std::collections::VecDeque;
use std::time::SystemTime;

use axum::extract::State;
use axum::response::Response;
use serde::Serialize;
use serde_json::Value;

use super::Answer;
use super::model::StreamConfig;
use crate::ApiState;
use crate::control_v1::authz::{self, Action};

/// How many changes are kept.
pub(crate) const KEEP: usize = 32;

/// One applied change of one stream.
#[derive(Debug, Clone)]
pub(crate) struct Change {
    pub(crate) n: u64,
    pub(crate) at: SystemTime,
    pub(crate) who: String,
    pub(crate) action: &'static str,
    pub(crate) stream: String,
    pub(crate) keys: Vec<String>,
    pub(crate) before: Option<StreamConfig>,
    pub(crate) after: Option<StreamConfig>,
    pub(crate) persisted: bool,
}

/// What a change is made of before it has a number and a time.
pub(crate) struct Record {
    pub(crate) who: String,
    pub(crate) action: &'static str,
    pub(crate) stream: String,
    pub(crate) before: Option<StreamConfig>,
    pub(crate) after: Option<StreamConfig>,
    pub(crate) persisted: bool,
}

/// The changes kept, oldest first, numbered from 1 without gaps or reuse.
#[derive(Debug, Default)]
pub(crate) struct History {
    last: u64,
    items: VecDeque<Change>,
}

impl History {
    /// Notes a change; the oldest one past [`KEEP`] is forgotten. Its number.
    pub(crate) fn record(&mut self, record: Record) -> u64 {
        self.last += 1;
        let keys = match (&record.before, &record.after) {
            (Some(before), Some(after)) => before.keys_differing(after),
            (None, Some(only)) | (Some(only), None) => {
                let mut keys = vec!["sources".to_owned()];
                keys.extend(only.options.keys().cloned());
                keys
            }
            (None, None) => Vec::new(),
        };
        self.items.push_back(Change {
            n: self.last,
            at: SystemTime::now(),
            who: record.who,
            action: record.action,
            stream: record.stream,
            keys,
            before: record.before,
            after: record.after,
            persisted: record.persisted,
        });
        while self.items.len() > KEEP {
            self.items.pop_front();
        }
        self.last
    }

    /// Change `n`, if it is still kept.
    pub(crate) fn get(&self, n: u64) -> Option<Change> {
        self.items.iter().find(|c| c.n == n).cloned()
    }

    /// The changes kept, newest first.
    pub(crate) fn newest_first(&self) -> Vec<Change> {
        self.items.iter().rev().cloned().collect()
    }
}

/// One entry as the listing shows it.
#[derive(Serialize)]
struct Shown {
    n: u64,
    at: String,
    who: String,
    action: &'static str,
    stream: String,
    keys: Vec<String>,
    persisted: bool,
    before: Option<Value>,
    after: Option<Value>,
}

impl Shown {
    fn of(change: &Change) -> Self {
        Self {
            n: change.n,
            at: crate::hls::playlist::rfc3339(change.at),
            who: change.who.clone(),
            action: change.action,
            stream: change.stream.clone(),
            keys: change.keys.clone(),
            persisted: change.persisted,
            before: change.before.as_ref().map(|c| c.view(&change.stream)),
            after: change.after.as_ref().map(|c| c.view(&change.stream)),
        }
    }
}

/// `GET /api/v1/config/history`: the last [`KEEP`] changes, newest first.
pub(crate) async fn list(State(state): State<ApiState>) -> Answer {
    // Who may read the configuration, or change a stream (and so needs the
    // number a rollback asks for).
    authz::allow(&state, Action::ConfigRead).or_else(|_| authz::allow(&state, Action::StreamChange))?;
    let changes = state.config_v1.history.lock().unwrap_or_else(std::sync::PoisonError::into_inner).newest_first();
    #[derive(Serialize)]
    struct Listed {
        keep: usize,
        item_count: usize,
        items: Vec<Shown>,
    }
    let items: Vec<Shown> = changes.iter().map(Shown::of).collect();
    let response: Response = crate::control_v1::ok(&Listed { keep: KEEP, item_count: items.len(), items });
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(stream: &str, before: Option<&str>, after: Option<&str>) -> Record {
        let config = |s: &str| StreamConfig { sources: vec![s.to_owned()], ..Default::default() };
        Record {
            who: "10.0.0.1 (basic)".to_owned(),
            action: "put",
            stream: stream.to_owned(),
            before: before.map(config),
            after: after.map(config),
            persisted: false,
        }
    }

    #[test]
    fn numbers_never_repeat_and_only_the_last_32_are_kept() {
        let mut history = History::default();
        for i in 0..40 {
            assert_eq!(history.record(record("cam", Some("a"), Some(&format!("b{i}")))), i + 1);
        }
        let kept = history.newest_first();
        assert_eq!(kept.len(), KEEP);
        assert_eq!((kept[0].n, kept[KEEP - 1].n), (40, 9));
        assert!(history.get(8).is_none(), "forgotten");
        assert!(history.get(9).is_some());
    }

    #[test]
    fn the_keys_say_what_a_change_touched() {
        let mut history = History::default();
        history.record(record("cam", None, Some("a")));
        history.record(record("cam", Some("a"), Some("b")));
        history.record(record("cam", Some("b"), None));
        let all = history.newest_first();
        assert_eq!(all[2].keys, ["sources"], "creation");
        assert_eq!(all[1].keys, ["sources"], "a changed source");
        assert_eq!(all[0].keys, ["sources"], "removal");
    }

    #[test]
    fn the_listing_redacts_what_the_entry_stores() {
        let mut history = History::default();
        history.record(record("cam", Some("rtsp://u:hunter2@h/x"), Some("rtsp://u:hunter3@h/x")));
        let shown = serde_json::to_string(&Shown::of(&history.newest_first()[0])).unwrap();
        assert!(!shown.contains("hunter"), "{shown}");
        assert!(history.get(1).unwrap().before.unwrap().sources[0].contains("hunter2"), "the rollback needs it");
    }
}
