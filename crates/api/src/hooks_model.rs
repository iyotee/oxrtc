//! What `GET /api/hooks` and its siblings say, and what the engine behind them
//! is asked (F23 HKB1): plain data, no behaviour. The hooks engine (the
//! `oxrtc-hooks` crate, which the binary wires in) fills these from its own
//! statistics through [`crate::HooksBackend`]; the API depends on none of it.
//!
//! Every text here is read by an operator or a script, so [`crate::hooks`]
//! passes each one through the redaction every answer goes through, and cuts
//! an endpoint's URL to its host (a webhook URL is a secret in its path).

use std::collections::BTreeMap;

use serde::Serialize;
use thiserror::Error;

/// Whether an endpoint is delivered to as usual, or has failed so many times
/// in a row that the engine tries it one request at a time (its circuit
/// breaker).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EndpointState {
    /// Deliveries go out as the queue and the rate allow.
    Ok,
    /// Failing in a row: one request at a time, spaced out.
    Suspect,
}

/// One endpoint of the `hooks:` section, as the engine keeps it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EndpointStatus {
    /// The name the file gives it.
    pub name: String,
    /// Its URL, redacted: scheme, host and port, never the path or the query.
    pub url: String,
    /// The event names (or patterns) it listens to.
    pub events: Vec<String>,
    /// The stream patterns it listens to; empty for every stream.
    pub streams: Vec<String>,
    /// Whether it is delivered to as usual or on its breaker.
    pub state: EndpointState,
    /// Events waiting for a delivery.
    pub queue_depth: u64,
    /// Deliveries ended, by outcome (`delivered`, `failed`, ...: the engine's
    /// own words, every one of them present from the start, at zero).
    pub outcomes: BTreeMap<String, u64>,
    /// Events never delivered, by reason (`full`, `expired`, `shutdown`,
    /// `rate`, `flushed`).
    pub drops: BTreeMap<String, u64>,
    /// Milliseconds since the Unix epoch of the last delivery that succeeded.
    pub last_success_ms: Option<u64>,
    /// The same, of the last that failed.
    pub last_failure_ms: Option<u64>,
    /// The HTTP status of the last attempt, when it got an answer.
    pub last_status: Option<u16>,
    /// The class of the last failure (`timeout`, `connect`, `status`, ...),
    /// never the receiver's words.
    pub last_error_class: Option<String>,
    /// Median time of a delivery attempt, in milliseconds.
    pub latency_p50_ms: Option<u64>,
    /// The 99th percentile of the same.
    pub latency_p99_ms: Option<u64>,
}

/// What the engine counts in all.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct HooksTotals {
    /// Events the engine took in.
    pub events: u64,
    /// Events waiting, over every endpoint.
    pub queued: u64,
    /// Requests under way.
    pub in_flight: u64,
    /// Deliveries ended, by outcome.
    pub outcomes: BTreeMap<String, u64>,
    /// Events never delivered, by reason.
    pub drops: BTreeMap<String, u64>,
}

/// `GET /api/hooks`: the engine in one answer.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct HooksStatus {
    /// Every endpoint, in the file's order.
    pub endpoints: Vec<EndpointStatus>,
    /// The engine's totals.
    pub totals: HooksTotals,
}

/// One delivery of the engine's ring, newest first on the page.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DeliveryView {
    /// The event's id, the same on every retry (the receiver's idempotency key).
    pub id: String,
    /// The endpoint it went to.
    pub endpoint: String,
    /// The event's type (`reader.started`).
    pub event: String,
    /// The stream it concerns, when it concerns one.
    pub stream: Option<String>,
    /// The process-wide sequence number.
    pub seq: u64,
    /// Milliseconds since the Unix epoch when the event was made.
    pub time_ms: u64,
    /// Attempts made.
    pub attempts: u32,
    /// How it ended (the engine's outcome words) or `pending`.
    pub outcome: String,
    /// The last attempt's HTTP status, when it got an answer.
    pub status: Option<u16>,
    /// The class of the last failure.
    pub error_class: Option<String>,
    /// The last attempt's duration, in milliseconds.
    pub latency_ms: Option<u64>,
    /// The start of the receiver's answer, control characters and anything
    /// that looks like a secret removed, at most 1 KiB.
    pub excerpt: Option<String>,
}

/// One kind of event the engine can send.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CatalogEntry {
    /// The stable name (`stream.available`).
    pub name: String,
    /// The MediaMTX hook it replaces, when there is one.
    pub mediamtx: Option<String>,
    /// The variables a template may read.
    pub variables: Vec<String>,
    /// What fires it.
    pub fired_by: String,
    /// `false` while nothing in this build emits it (its lane has not landed):
    /// it can be listed in a rule, and works the day it is.
    pub fired: bool,
}

/// What `POST /api/hooks/test` asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestRequest {
    /// The configured endpoint to send to.
    pub endpoint: String,
    /// The event's type; the engine's own `external.test`-like default when `None`.
    pub event: Option<String>,
    /// The stream the synthetic event names, when given.
    pub stream: Option<String>,
}

/// How a test delivery ended.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TestOutcome {
    /// The synthetic event's id.
    pub id: String,
    /// How it ended (the engine's outcome words).
    pub outcome: String,
    /// The receiver's HTTP status, when it answered.
    pub status: Option<u16>,
    /// The class of the failure.
    pub error_class: Option<String>,
    /// The request's duration, in milliseconds.
    pub latency_ms: Option<u64>,
}

/// What `POST /api/hooks/flush` dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct FlushOutcome {
    /// Events taken out of the queue, never delivered (counted as `flushed`).
    pub dropped: u64,
}

/// Why the engine refused a request of the API.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum HooksError {
    /// No endpoint of that name (`404`).
    #[error("endpoint not found")]
    UnknownEndpoint,
    /// No event of that name in the catalogue (`400`).
    #[error("unknown event: {0}")]
    UnknownEvent(String),
    /// The request is not one the engine can make (`400`).
    #[error("{0}")]
    Invalid(String),
    /// Anything else (`500`).
    #[error("internal error: {0}")]
    Internal(String),
}
