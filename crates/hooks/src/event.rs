//! The envelope of one event: what a receiver is sent and what a rule
//! matches. Built by [`EventFactory`], which owns the process's sequence and
//! boot id, so no two events share a `seq` and every id is fresh.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};

use crate::kind::{EventKind, KindError};
use crate::rfc3339;

/// The most a `data` object may serialise to; beyond it the biggest values
/// are replaced by `null` and the event says so.
pub const DATA_MAX_BYTES: usize = 16 * 1024;

/// One event, ready for the engine. `data` never holds a credential: the
/// code that builds it passes redacted values only (`docs/HOOKS.md`).
#[derive(Debug, Clone, PartialEq)]
pub struct HookEvent {
    /// 32 hex digits from the operating system's random source; the same on
    /// every retry (the receiver's idempotency key).
    pub id: String,
    /// The catalogue entry.
    pub kind: EventKind,
    /// The `<name>` of an `external.<name>` event, else `None`.
    pub external: Option<String>,
    /// Unix milliseconds.
    pub time_ms: u64,
    /// Per process, from 1, never repeated.
    pub seq: u64,
    /// The stream the event is about, if any.
    pub stream: Option<String>,
    /// The kind's own fields, at most [`DATA_MAX_BYTES`] serialised.
    pub data: Map<String, Value>,
    /// Some values of `data` were replaced by `null` to fit the cap.
    pub data_truncated: bool,
}

/// What the envelope says of the server that sends it.
#[derive(Debug, Clone, Copy)]
pub struct ServerInfo<'a> {
    /// `hooks.server_name` (default `oxrtc`).
    pub name: &'a str,
    /// The crate version.
    pub version: &'a str,
}

impl HookEvent {
    /// The wire name: `reader.started`, `external.deploy`.
    #[must_use]
    pub fn type_name(&self) -> String {
        match &self.external {
            Some(name) => format!("{}.{name}", self.kind.name()),
            None => self.kind.name().to_owned(),
        }
    }

    /// The JSON body a receiver gets (`docs/HOOKS.md`, "Envelope").
    /// `boot_id` is the factory's.
    #[must_use]
    pub fn envelope(&self, server: ServerInfo<'_>, boot_id: &str) -> Value {
        let mut body = json!({
            "id": self.id,
            "type": self.type_name(),
            "time": rfc3339::format(self.time_ms),
            "seq": self.seq,
            "server": { "name": server.name, "version": server.version, "boot_id": boot_id },
            "stream": self.stream,
            "data": self.data,
        });
        if let (true, Some(map)) = (self.data_truncated, body.as_object_mut()) {
            map.insert("data_truncated".to_owned(), Value::Bool(true));
        }
        body
    }
}

/// Makes events: owns the sequence and the boot id of this process.
#[derive(Debug)]
pub struct EventFactory {
    boot_id: String,
    seq: AtomicU64,
}

impl Default for EventFactory {
    fn default() -> Self {
        Self::new()
    }
}

impl EventFactory {
    /// A factory with a fresh random boot id (16 hex digits) and sequence 0.
    #[must_use]
    pub fn new() -> Self {
        Self { boot_id: random_hex::<8>(), seq: AtomicU64::new(0) }
    }

    /// The id of this process's run, in every envelope.
    #[must_use]
    pub fn boot_id(&self) -> &str {
        &self.boot_id
    }

    /// An event of a catalogue kind, stamped with now. A `data` that is not
    /// an object is kept as `{"value": ...}`.
    #[must_use]
    pub fn make(&self, kind: EventKind, stream: Option<&str>, data: Value) -> HookEvent {
        self.make_at(now_ms(), kind, None, stream, data)
    }

    /// The caller's own event, `external.<name>`.
    ///
    /// # Errors
    /// [`KindError::BadExternalName`] when `name` is not valid after `external.`.
    pub fn make_external(&self, name: &str, stream: Option<&str>, data: Value) -> Result<HookEvent, KindError> {
        if !crate::kind::valid_external_name(name) {
            return Err(KindError::BadExternalName);
        }
        Ok(self.make_at(now_ms(), EventKind::External, Some(name.to_owned()), stream, data))
    }

    /// [`EventFactory::make`] with the clock given, for tests and replays.
    #[must_use]
    pub fn make_at(
        &self,
        time_ms: u64,
        kind: EventKind,
        external: Option<String>,
        stream: Option<&str>,
        data: Value,
    ) -> HookEvent {
        let map = match data {
            Value::Object(map) => map,
            Value::Null => Map::new(),
            other => Map::from_iter([("value".to_owned(), other)]),
        };
        let (data, data_truncated) = cap_data(map, DATA_MAX_BYTES);
        HookEvent {
            id: random_hex::<16>(),
            kind,
            external,
            time_ms,
            seq: self.seq.fetch_add(1, Ordering::Relaxed) + 1,
            stream: stream.map(str::to_owned),
            data,
            data_truncated,
        }
    }
}

/// `map` itself when it serialises within `max` bytes; otherwise the same
/// keys with the biggest values (then the next, ...) replaced by `null`
/// until it fits, and every key dropped if even that is not enough.
#[must_use]
pub fn cap_data(mut map: Map<String, Value>, max: usize) -> (Map<String, Value>, bool) {
    let size = |m: &Map<String, Value>| serde_json::to_vec(m).map_or(usize::MAX, |v| v.len());
    let mut total = size(&map);
    if total <= max {
        return (map, false);
    }
    let mut by_size: Vec<(usize, String)> =
        map.iter().map(|(key, value)| (serde_json::to_vec(value).map_or(0, |v| v.len()), key.clone())).collect();
    // Biggest first; the key breaks ties so that the result is deterministic.
    by_size.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    for (len, key) in by_size {
        if total <= max {
            break;
        }
        if let Some(slot) = map.get_mut(&key) {
            *slot = Value::Null;
            total = total.saturating_sub(len.saturating_sub(4));
        }
    }
    if total > max {
        map.clear();
    }
    (map, true)
}

/// Unix milliseconds now (0 if the clock is before 1970).
#[must_use]
pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// `N` random bytes as lower-case hex. The operating system's random source;
/// if it fails (it does not, on a supported platform) the process's own
/// generator stands in: an id is an idempotency key, not a secret.
pub(crate) fn random_hex<const N: usize>() -> String {
    let mut bytes = [0u8; N];
    if getrandom::fill(&mut bytes).is_err() {
        bytes.iter_mut().for_each(|b| *b = fastrand::u8(..));
    }
    let mut out = String::with_capacity(N * 2);
    for byte in bytes {
        out.push(char::from_digit(u32::from(byte >> 4), 16).unwrap_or('0'));
        out.push(char::from_digit(u32::from(byte & 15), 16).unwrap_or('0'));
    }
    out
}
