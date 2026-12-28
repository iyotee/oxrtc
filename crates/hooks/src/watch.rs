//! The events the engine makes itself, from the ones it is given: a stream
//! nobody reads (`stream.unwatched`), a source that keeps failing
//! (`source.failed`) and comes back (`source.recovered`), and the sign of life
//! (`server.keepalive`). Pure: the clock is the caller's, so a test moves it.
//!
//! Its input is the catalogue's own events: `reader.started` and
//! `reader.stopped` count readers, `source.state` (`data.state`: `retrying`
//! with `data.attempt`, `failed`, `running`) counts failures, `stream.removed`
//! forgets a stream.

use std::collections::HashMap;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::time::Instant;

use crate::event::HookEvent;
use crate::kind::EventKind;

/// Streams and sources followed at most: a hostile stream name cannot grow the maps.
pub const MAX_TRACKED: usize = 16_384;

/// What the engine was asked to watch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WatchConfig {
    /// `hooks.keepalive_seconds`: 0 is off.
    pub keepalive_seconds: u32,
    /// `hooks.unwatched_seconds`: 0 is off.
    pub unwatched_seconds: u32,
    /// `hooks.source_failed_after`.
    pub source_failed_after: u32,
}

/// An event to make, with its data.
#[derive(Debug, Clone, PartialEq)]
pub struct Derived {
    /// Its kind.
    pub kind: EventKind,
    /// Its stream.
    pub stream: Option<String>,
    /// Its data.
    pub data: Value,
}

#[derive(Debug)]
struct StreamWatch {
    readers: u32,
    /// When there was last nobody reading (or the stream was first seen).
    quiet_since: Instant,
    told: bool,
}

#[derive(Debug, Default)]
struct SourceWatch {
    failures: u32,
    told: bool,
}

/// The observer.
#[derive(Debug)]
pub struct Observer {
    cfg: WatchConfig,
    streams: HashMap<String, StreamWatch>,
    sources: HashMap<(String, String), SourceWatch>,
    started: Instant,
    next_keepalive: Option<Instant>,
}

impl Observer {
    /// An observer that starts now.
    #[must_use]
    pub fn new(cfg: WatchConfig, now: Instant) -> Self {
        let next_keepalive =
            (cfg.keepalive_seconds > 0).then(|| now + Duration::from_secs(u64::from(cfg.keepalive_seconds)));
        Self { cfg, streams: HashMap::new(), sources: HashMap::new(), started: now, next_keepalive }
    }

    /// Whether the observer ever has anything to say on its own clock.
    #[must_use]
    pub fn needs_ticks(&self) -> bool {
        self.cfg.keepalive_seconds > 0 || self.cfg.unwatched_seconds > 0
    }

    fn track(&mut self, stream: &str, now: Instant) -> Option<&mut StreamWatch> {
        if !self.streams.contains_key(stream) && self.streams.len() >= MAX_TRACKED {
            return None;
        }
        Some(self.streams.entry(stream.to_owned()).or_insert(StreamWatch { readers: 0, quiet_since: now, told: false }))
    }

    /// Reads one event; returns what it makes happen.
    pub fn observe(&mut self, event: &HookEvent, now: Instant) -> Vec<Derived> {
        let Some(stream) = event.stream.as_deref() else { return Vec::new() };
        match event.kind {
            EventKind::StreamCreated | EventKind::StreamAvailable => {
                self.track(stream, now);
            }
            EventKind::ReaderStarted => {
                if let Some(watch) = self.track(stream, now) {
                    watch.readers = watch.readers.saturating_add(1);
                    watch.told = false;
                }
            }
            EventKind::ReaderStopped => {
                if let Some(watch) = self.track(stream, now) {
                    watch.readers = watch.readers.saturating_sub(1);
                    if watch.readers == 0 {
                        watch.quiet_since = now;
                    }
                }
            }
            EventKind::StreamRemoved => {
                self.streams.remove(stream);
                self.sources.retain(|(s, _), _| s != stream);
            }
            EventKind::SourceState => return self.source_state(stream, event),
            _ => {}
        }
        Vec::new()
    }

    fn source_state(&mut self, stream: &str, event: &HookEvent) -> Vec<Derived> {
        let id = event.data.get("source_id").and_then(Value::as_str).unwrap_or_default().to_owned();
        let key = (stream.to_owned(), id);
        if !self.sources.contains_key(&key) && self.sources.len() >= MAX_TRACKED {
            return Vec::new();
        }
        let watch = self.sources.entry(key).or_default();
        let state = event.data.get("state").and_then(Value::as_str).unwrap_or_default();
        let error = event.data.get("error").cloned().unwrap_or(Value::Null);
        match state {
            "retrying" | "failed" => {
                let attempts = event
                    .data
                    .get("attempt")
                    .and_then(Value::as_u64)
                    .map_or(watch.failures + 1, |a| u32::try_from(a).unwrap_or(u32::MAX));
                watch.failures = attempts.max(watch.failures);
                if !watch.told && (state == "failed" || watch.failures >= self.cfg.source_failed_after) {
                    watch.told = true;
                    return vec![Derived {
                        kind: EventKind::SourceFailed,
                        stream: Some(stream.to_owned()),
                        data: json!({
                            "source_id": event.data.get("source_id"),
                            "source_type": event.data.get("source_type"),
                            "failures": watch.failures,
                            "error": error,
                        }),
                    }];
                }
            }
            "running" | "publishing" => {
                let was = std::mem::take(&mut watch.told);
                let failures = std::mem::take(&mut watch.failures);
                if was {
                    return vec![Derived {
                        kind: EventKind::SourceRecovered,
                        stream: Some(stream.to_owned()),
                        data: json!({
                            "source_id": event.data.get("source_id"),
                            "source_type": event.data.get("source_type"),
                            "failures": failures,
                        }),
                    }];
                }
            }
            _ => {}
        }
        Vec::new()
    }

    /// What the clock makes happen at `now`: the keepalive, and the streams
    /// that have been quiet long enough.
    pub fn tick(&mut self, now: Instant) -> Vec<Derived> {
        let mut out = Vec::new();
        if let Some(at) = self.next_keepalive
            && now >= at
        {
            let every = Duration::from_secs(u64::from(self.cfg.keepalive_seconds));
            out.push(Derived {
                kind: EventKind::ServerKeepalive,
                stream: None,
                data: json!({"uptime_seconds": now.saturating_duration_since(self.started).as_secs()}),
            });
            let mut next = at + every;
            while next <= now {
                next += every;
            }
            self.next_keepalive = Some(next);
        }
        if self.cfg.unwatched_seconds > 0 {
            let after = Duration::from_secs(u64::from(self.cfg.unwatched_seconds));
            let mut names: Vec<&String> = self.streams.keys().collect();
            names.sort();
            let due: Vec<String> = names
                .into_iter()
                .filter(|name| {
                    self.streams.get(*name).is_some_and(|w| {
                        w.readers == 0 && !w.told && now.saturating_duration_since(w.quiet_since) >= after
                    })
                })
                .cloned()
                .collect();
            for name in due {
                if let Some(watch) = self.streams.get_mut(&name) {
                    watch.told = true;
                    out.push(Derived {
                        kind: EventKind::StreamUnwatched,
                        stream: Some(name),
                        data: json!({"seconds": now.saturating_duration_since(watch.quiet_since).as_secs()}),
                    });
                }
            }
        }
        out
    }

    /// The next instant [`Observer::tick`] has something to do, if any.
    #[must_use]
    pub fn next_tick(&self) -> Option<Instant> {
        let after =
            (self.cfg.unwatched_seconds > 0).then(|| Duration::from_secs(u64::from(self.cfg.unwatched_seconds)));
        let unwatched = after.and_then(|after| {
            self.streams.values().filter(|w| w.readers == 0 && !w.told).map(|w| w.quiet_since + after).min()
        });
        [self.next_keepalive, unwatched].into_iter().flatten().min()
    }
}

#[cfg(test)]
#[path = "watch_tests.rs"]
mod tests;
