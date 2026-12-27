//! The streams the shim made, and the only ones its management routes touch.
//!
//! go2rtc 1.9.15's shim lists nothing and replaces any stream of the id it
//! is given, the operator's included. Here a stream is the shim's only while
//! the hub's stream of that name still reads the source the shim set: an
//! operator who replaces it through `PUT /api/streams` takes it over, and the
//! shim forgets it (it is never removed by the shim's idle sweep then). An id
//! whose stream name belongs to a stream the shim did not make is refused,
//! never overwritten. What the shim made is bounded (`api.rtsp_to_web_max`)
//! and removed `api.rtsp_to_web_idle_s` after its last viewer.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use axum::http::StatusCode;
use oxrtc_core::{Hub, HubError, SourceSpec, Stream};
use tokio::time::Instant;

use super::forms::{Definition, stream_name};

/// Why a management route refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The request is wrong (`400`).
    Bad(String),
    /// There is no such stream of the shim's (`404`).
    NotFound(String),
    /// The stream exists and is not the shim's, or the shim's differs (`409`).
    Conflict(String),
    /// A bound is reached (`429`).
    Full(String),
}

impl Refusal {
    /// The status and the reason.
    pub fn parts(&self) -> (StatusCode, &str) {
        match self {
            Self::Bad(reason) => (StatusCode::BAD_REQUEST, reason),
            Self::NotFound(reason) => (StatusCode::NOT_FOUND, reason),
            Self::Conflict(reason) => (StatusCode::CONFLICT, reason),
            Self::Full(reason) => (StatusCode::TOO_MANY_REQUESTS, reason),
        }
    }
}

/// What the shim shows of one of its streams.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    /// The id.
    pub id: String,
    /// The stream's name as its client gave it, if any.
    pub label: String,
    /// Channel 0's name.
    pub channel: String,
    /// Channel 0's address, redacted.
    pub url: String,
}

struct Entry {
    name: String,
    label: Option<String>,
    channel: Option<String>,
    url: String,
    /// When the stream was last busy or touched; it is removed once it has
    /// been quiet for the idle time.
    quiet_since: Instant,
    /// Whether the last sweep saw a consumer.
    busy: bool,
}

#[derive(Default)]
struct Inner {
    entries: BTreeMap<String, Entry>,
    sweeping: bool,
}

/// The shim's own streams.
#[derive(Default)]
pub struct Registry {
    inner: Mutex<Inner>,
}

/// The shim's stream in the hub: the stream `entry` names while it still reads
/// the source the shim set.
fn mine(hub: &Hub, entry: &Entry) -> Option<Arc<Stream>> {
    let stream = hub.get(&entry.name)?;
    let spec = SourceSpec::parse(&entry.url).ok()?;
    stream.specs().any(|held| held == spec).then_some(stream)
}

fn refusal_of(error: &HubError) -> Refusal {
    match error {
        HubError::TooManyStreams => Refusal::Full("too many streams (api.max_streams)".to_owned()),
        other => Refusal::Bad(other.to_string()),
    }
}

impl Registry {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Forgets what the hub no longer holds as the shim set it.
    fn prune(inner: &mut Inner, hub: &Hub) {
        inner.entries.retain(|_, entry| mine(hub, entry).is_some());
    }

    /// The reason a name that is not the shim's blocks `id`, or `NotFound`.
    fn absent_or_foreign(hub: &Hub, id: &str) -> Refusal {
        if hub.get(&stream_name(id)).is_some() {
            Refusal::Conflict(format!("stream {id} exists and was not made through this interface"))
        } else {
            Refusal::NotFound("stream not found".to_owned())
        }
    }

    /// Makes the stream of `id` from `definition`: no stream of that name may
    /// exist unless it is already the shim's with the same source (then the
    /// call changes nothing, as a client that adds twice expects).
    pub fn add(
        self: &Arc<Self>,
        hub: &Arc<Hub>,
        max: usize,
        idle: Duration,
        id: &str,
        definition: &Definition,
    ) -> Result<(), Refusal> {
        let name = stream_name(id);
        let mut inner = self.lock();
        Self::prune(&mut inner, hub);
        if let Some(entry) = inner.entries.get_mut(id) {
            if entry.url == definition.url {
                entry.label.clone_from(&definition.name);
                entry.channel.clone_from(&definition.channel_name);
                return Ok(());
            }
            return Err(Refusal::Conflict(format!("stream {id} already exists: edit it")));
        }
        if inner.entries.values().any(|entry| entry.name == name) {
            return Err(Refusal::Conflict(format!("stream name {name} is taken by another id")));
        }
        if hub.get(&name).is_some() {
            return Err(Refusal::Conflict(format!("stream {id} exists and was not made through this interface")));
        }
        if inner.entries.len() >= max {
            return Err(Refusal::Full(format!("at most {max} streams through this interface (api.rtsp_to_web_max)")));
        }
        hub.upsert(&name, &[definition.url.as_str()]).map_err(|error| refusal_of(&error))?;
        inner.entries.insert(
            id.to_owned(),
            Entry {
                name,
                label: definition.name.clone(),
                channel: definition.channel_name.clone(),
                url: definition.url.clone(),
                quiet_since: Instant::now(),
                busy: false,
            },
        );
        let start = !std::mem::replace(&mut inner.sweeping, true);
        drop(inner);
        if start {
            self.clone().sweep_in_background(hub.clone(), idle);
        }
        Ok(())
    }

    /// Changes the source of the shim's stream `id`; its viewers stay.
    pub fn edit(&self, hub: &Arc<Hub>, id: &str, definition: &Definition) -> Result<(), Refusal> {
        let mut inner = self.lock();
        Self::prune(&mut inner, hub);
        let Some(entry) = inner.entries.get_mut(id) else {
            return Err(Self::absent_or_foreign(hub, id));
        };
        hub.upsert(&entry.name, &[definition.url.as_str()]).map_err(|error| refusal_of(&error))?;
        entry.url.clone_from(&definition.url);
        if definition.name.is_some() {
            entry.label.clone_from(&definition.name);
        }
        if definition.channel_name.is_some() {
            entry.channel.clone_from(&definition.channel_name);
        }
        entry.quiet_since = Instant::now();
        entry.busy = false;
        Ok(())
    }

    /// Removes the shim's stream `id`; its viewers end.
    pub fn remove(&self, hub: &Arc<Hub>, id: &str) -> Result<(), Refusal> {
        let mut inner = self.lock();
        Self::prune(&mut inner, hub);
        let Some(entry) = inner.entries.remove(id) else {
            return Err(Self::absent_or_foreign(hub, id));
        };
        hub.remove(&entry.name);
        Ok(())
    }

    /// Starts the sources of the shim's stream `id` again.
    pub fn reload(&self, hub: &Arc<Hub>, id: &str) -> Result<(), Refusal> {
        let mut inner = self.lock();
        Self::prune(&mut inner, hub);
        let Some(entry) = inner.entries.get(id) else {
            return Err(Self::absent_or_foreign(hub, id));
        };
        hub.restart(&entry.name);
        Ok(())
    }

    /// One of the shim's streams, shown.
    pub fn show(&self, hub: &Hub, id: &str) -> Result<Shown, Refusal> {
        let mut inner = self.lock();
        Self::prune(&mut inner, hub);
        inner.entries.get(id).map(|entry| shown(id, entry)).ok_or_else(|| Self::absent_or_foreign(hub, id))
    }

    /// Every stream of the shim's, by id.
    pub fn list(&self, hub: &Hub) -> Vec<Shown> {
        let mut inner = self.lock();
        Self::prune(&mut inner, hub);
        inner.entries.iter().map(|(id, entry)| shown(id, entry)).collect()
    }

    /// A viewer is coming to `id`: it is not idle. Anything else is not the
    /// shim's, and nothing changes.
    pub fn touch(&self, id: &str) {
        if let Some(entry) = self.lock().entries.get_mut(id) {
            entry.quiet_since = Instant::now();
            entry.busy = false;
        }
    }

    /// Removes what has been quiet for `idle`; whether nothing is left to watch.
    fn sweep(&self, hub: &Hub, idle: Duration) -> bool {
        let mut inner = self.lock();
        let now = Instant::now();
        let mut forgotten = Vec::new();
        let mut expired = Vec::new();
        for (id, entry) in &mut inner.entries {
            let Some(stream) = mine(hub, entry) else {
                forgotten.push(id.clone());
                continue;
            };
            if !stream.snapshot().consumers.is_empty() {
                entry.quiet_since = now;
                entry.busy = true;
            } else if entry.busy {
                // The viewers went since the last sweep: the idle time
                // counts from here, never from before they left.
                entry.quiet_since = now;
                entry.busy = false;
            } else if now.saturating_duration_since(entry.quiet_since) >= idle {
                expired.push(id.clone());
            }
        }
        for id in forgotten {
            inner.entries.remove(&id);
        }
        for id in expired {
            if let Some(entry) = inner.entries.remove(&id) {
                hub.remove(&entry.name);
                tracing::info!(stream = %entry.name, "rtsptoweb: stream removed, idle");
            }
        }
        let done = inner.entries.is_empty();
        if done {
            inner.sweeping = false;
        }
        done
    }

    fn sweep_in_background(self: Arc<Self>, hub: Arc<Hub>, idle: Duration) {
        let tick = (idle / 8).clamp(Duration::from_millis(250), Duration::from_secs(15));
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(tick).await;
                if self.sweep(&hub, idle) {
                    return;
                }
            }
        });
    }
}

fn shown(id: &str, entry: &Entry) -> Shown {
    Shown {
        id: id.to_owned(),
        label: entry.label.clone().unwrap_or_else(|| id.to_owned()),
        channel: entry.channel.clone().unwrap_or_else(|| "ch1".to_owned()),
        url: oxrtc_core::spec::redact(&entry.url),
    }
}
