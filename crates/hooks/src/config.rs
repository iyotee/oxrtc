//! The typed `hooks:` section (`docs/HOOKS.md`, "Configuration"): what the
//! file's keys become once every one is checked.
//!
//! The YAML is read in `oxrtc-api` (`config/hooks.rs`), which checks each
//! value's shape and range and hands the endpoint over as a [`RawEndpoint`];
//! [`Endpoint::build`] does the checks that tie keys together and parses the
//! templates, selectors and addresses. Every error names a key and never a
//! value: a URL carries a token, a header a credential.

use std::collections::BTreeSet;

use thiserror::Error;

use crate::select::{EventSelector, StreamSelector};
use crate::template::{Context, Template};
use crate::url::UrlTemplate;

/// Most endpoints written in `hooks.endpoints`.
pub const MAX_ENDPOINTS: usize = 32;
/// Most rules in all: the endpoints and what `hooks.streams` compiles into.
pub const MAX_RULES: usize = 256;
/// Most regular expressions in all the selectors.
pub const MAX_REGEXES: usize = 64;
/// Most headers of an endpoint, written and from the environment together.
pub const MAX_HEADERS: usize = 16;
/// Longest header value, in bytes.
pub const MAX_HEADER_VALUE: usize = 1024;
/// Most URLs under one hook of `hooks.streams.<n>`.
pub const MAX_URLS_PER_HOOK: usize = 8;

/// The default and the range of each number (`docs/CONFIGURATION.md` says
/// the same; `apps/oxrtc/tests` holds the page to these).
pub mod limits {
    /// A `(default, min, max)`.
    pub type Range = (u32, u32, u32);

    /// `hooks.keepalive_seconds`: 0 (off), or 5 to a day.
    pub const KEEPALIVE_SECONDS: Range = (0, 0, 86_400);
    /// The least non-zero `hooks.keepalive_seconds`.
    pub const KEEPALIVE_MIN_SECONDS: u32 = 5;
    /// `hooks.unwatched_seconds`: 0 (off), or 1 to a day.
    pub const UNWATCHED_SECONDS: Range = (0, 0, 86_400);
    /// `hooks.source_failed_after`.
    pub const SOURCE_FAILED_AFTER: Range = (3, 1, 100);
    /// `hooks.shutdown_flush_ms`.
    pub const SHUTDOWN_FLUSH_MS: Range = (2000, 0, 10_000);
    /// `hooks.max_in_flight`.
    pub const MAX_IN_FLIGHT: Range = (32, 1, 1024);
    /// `timeout_ms`.
    pub const TIMEOUT_MS: Range = (5000, 100, 60_000);
    /// `connect_timeout_ms`.
    pub const CONNECT_TIMEOUT_MS: Range = (2000, 100, 30_000);
    /// `retries`.
    pub const RETRIES: Range = (4, 0, 10);
    /// `retry_max_ms`.
    pub const RETRY_MAX_MS: Range = (60_000, 100, 600_000);
    /// `retry_window_seconds`.
    pub const RETRY_WINDOW_SECONDS: Range = (300, 1, 86_400);
    /// `concurrency`.
    pub const CONCURRENCY: Range = (4, 1, 64);
    /// `queue`.
    pub const QUEUE: Range = (256, 1, 65_536);
    /// `rate_per_second`.
    pub const RATE_PER_SECOND: Range = (50, 1, 10_000);
    /// `batch.max`.
    pub const BATCH_MAX: Range = (50, 1, 1000);
    /// `batch.wait_ms`.
    pub const BATCH_WAIT_MS: Range = (200, 10, 60_000);
}

/// The reader kinds `hooks.reader_kinds` chooses from.
pub const READER_KINDS: &[&str] =
    &["rtsp", "rtsps", "rtmp", "rtmps", "srt", "webrtc", "hls_session", "moq", "mp4", "mjpeg", "ws"];

/// A key refused. `key` is relative to the section (`endpoints.nvr.url`).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{key}: {reason}")]
pub struct ConfigError {
    /// The key.
    pub key: String,
    /// What is wrong with it; never a value.
    pub reason: String,
}

impl ConfigError {
    /// An error on `key`.
    pub fn new(key: impl Into<String>, reason: impl Into<String>) -> Self {
        Self { key: key.into(), reason: reason.into() }
    }

    /// The same error under a longer key.
    #[must_use]
    pub fn under(self, prefix: &str) -> Self {
        Self { key: format!("{prefix}.{}", self.key), reason: self.reason }
    }
}

/// The request's verb.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Method {
    /// The default.
    #[default]
    Post,
    /// `PUT`.
    Put,
    /// `PATCH`.
    Patch,
    /// `GET`: no body.
    Get,
}

impl Method {
    /// The words the file takes.
    pub const WORDS: &'static [&'static str] = &["POST", "PUT", "PATCH", "GET"];

    /// Reads a word, in any case.
    #[must_use]
    pub fn parse(word: &str) -> Option<Self> {
        match word.to_ascii_uppercase().as_str() {
            "POST" => Some(Self::Post),
            "PUT" => Some(Self::Put),
            "PATCH" => Some(Self::Patch),
            "GET" => Some(Self::Get),
            _ => None,
        }
    }
}

/// What a full queue does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OnFull {
    /// The default: the newest state matters.
    #[default]
    DropOldest,
    /// Keep what is queued.
    DropNew,
}

impl OnFull {
    /// The words the file takes.
    pub const WORDS: &'static [&'static str] = &["drop_oldest", "drop_new"];
}

/// The body of a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Body {
    /// The envelope as JSON.
    Json,
    /// The envelope's fields as a form.
    Form,
    /// No body (the default of a `GET`).
    None,
    /// The operator's own text.
    Template(Template),
}

/// The words of `body:`.
pub const BODY_WORDS: &[&str] = &["json", "form", "none", "template"];

/// `batch:`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Batch {
    /// Events in one request, at most.
    pub max: u32,
    /// How long the first event waits for company.
    pub wait_ms: u32,
}

/// `tls:`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Tls {
    /// A private authority, in PEM.
    pub ca_file: Option<String>,
    /// The SHA-256 of the server's certificate.
    pub pin_sha256: Option<[u8; 32]>,
    /// No verification at all: a warning at start.
    pub insecure: bool,
}

/// What the file gave for one endpoint, before the keys are tied together.
#[derive(Debug, Clone, Default)]
pub struct RawEndpoint {
    /// `url`.
    pub url: Option<String>,
    /// `method`.
    pub method: Option<Method>,
    /// `events`.
    pub events: Option<Vec<String>>,
    /// `streams`.
    pub streams: Option<Vec<String>>,
    /// `body`.
    pub body: Option<String>,
    /// `body_template`.
    pub body_template: Option<String>,
    /// `content_type`.
    pub content_type: Option<String>,
    /// `headers`.
    pub headers: Vec<(String, String)>,
    /// `headers_env`: header name and the variable that holds its value.
    pub headers_env: Vec<(String, String)>,
    /// `secret_env`.
    pub secret_env: Option<String>,
    /// `secret_env_next`.
    pub secret_env_next: Option<String>,
    /// The numbers, each `None` for its default.
    pub timeout_ms: Option<u32>,
    /// `connect_timeout_ms`.
    pub connect_timeout_ms: Option<u32>,
    /// `retries`.
    pub retries: Option<u32>,
    /// `retry_max_ms`.
    pub retry_max_ms: Option<u32>,
    /// `retry_window_seconds`.
    pub retry_window_seconds: Option<u32>,
    /// `concurrency`.
    pub concurrency: Option<u32>,
    /// `ordered`.
    pub ordered: Option<bool>,
    /// `queue`.
    pub queue: Option<u32>,
    /// `on_full`.
    pub on_full: Option<OnFull>,
    /// `rate_per_second`.
    pub rate_per_second: Option<u32>,
    /// `batch.max`.
    pub batch_max: Option<u32>,
    /// `batch.wait_ms`.
    pub batch_wait_ms: Option<u32>,
    /// `tls.ca_file`.
    pub tls_ca_file: Option<String>,
    /// `tls.pin_sha256`.
    pub tls_pin_sha256: Option<String>,
    /// `tls.insecure`.
    pub tls_insecure: Option<bool>,
}

/// One place a hook is delivered to, with its rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    /// The key it was written under, or `<stream>.<hook>` for `hooks.streams`.
    pub name: String,
    /// Where it goes.
    pub url: UrlTemplate,
    /// The verb.
    pub method: Method,
    /// The rule's events.
    pub events: EventSelector,
    /// The rule's streams.
    pub streams: StreamSelector,
    /// The body.
    pub body: Body,
    /// The `Content-Type` of the body (none for no body).
    pub content_type: Option<String>,
    /// Written headers, their values templates.
    pub headers: Vec<(String, Template)>,
    /// Headers whose value is read from the environment: name, variable.
    pub headers_env: Vec<(String, String)>,
    /// The variable holding the signing secret.
    pub secret_env: Option<String>,
    /// The variable holding the next one, during a rotation.
    pub secret_env_next: Option<String>,
    /// The request's whole deadline.
    pub timeout_ms: u32,
    /// The connection's deadline.
    pub connect_timeout_ms: u32,
    /// Attempts after the first.
    pub retries: u32,
    /// The longest wait between attempts.
    pub retry_max_ms: u32,
    /// An event older than this is dropped as expired.
    pub retry_window_seconds: u32,
    /// Requests in flight at once.
    pub concurrency: u32,
    /// Events of one stream are delivered in order.
    pub ordered: bool,
    /// Events queued at most.
    pub queue: u32,
    /// What a full queue does.
    pub on_full: OnFull,
    /// The token bucket's rate; its burst is twice it.
    pub rate_per_second: u32,
    /// Several events in one request.
    pub batch: Option<Batch>,
    /// TLS.
    pub tls: Tls,
    /// Compiled from `hooks.streams` and not written under `hooks.endpoints`.
    pub sugar: bool,
}

pub(crate) fn is_env_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    !name.is_empty()
        && name.len() <= 128
        && bytes.next().is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn is_token(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

/// Headers the server sets itself or that would change how the request is framed.
const FORBIDDEN_HEADERS: &[&str] = &[
    "host",
    "content-length",
    "content-type",
    "transfer-encoding",
    "connection",
    "user-agent",
    "te",
    "trailer",
    "upgrade",
    "expect",
    "keep-alive",
    "proxy-authorization",
    "proxy-connection",
    "content-encoding",
];

fn header_name_error(name: &str) -> Option<&'static str> {
    let lower = name.to_ascii_lowercase();
    if !is_token(name) {
        Some("not a header name (letters, digits and !#$%&'*+-.^_`|~)")
    } else if FORBIDDEN_HEADERS.contains(&lower.as_str()) {
        Some("a header the server sets itself (content_type sets Content-Type)")
    } else if lower.starts_with("webhook-") || lower.starts_with("x-oxrtc-") {
        Some("a header of the signature or of the delivery, set by the server")
    } else {
        None
    }
}

/// `ab:cd:...` or plain hex, 32 bytes.
fn parse_pin(text: &str) -> Option<[u8; 32]> {
    let hex: Vec<u8> = text.bytes().filter(|b| *b != b':').collect();
    if hex.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (slot, pair) in out.iter_mut().zip(hex.chunks(2)) {
        let high = char::from(*pair.first()?).to_digit(16)?;
        let low = char::from(*pair.get(1)?).to_digit(16)?;
        *slot = u8::try_from(high * 16 + low).ok()?;
    }
    Some(out)
}

fn content_type_ok(text: &str) -> bool {
    let (essence, _) = text.split_once(';').unwrap_or((text, ""));
    text.len() <= 128
        && !text.bytes().any(|b| b < b' ' || b == 0x7f)
        && essence.trim().split_once('/').is_some_and(|(a, b)| is_token(a) && is_token(b))
}

fn err(key: &str, reason: impl Into<String>) -> ConfigError {
    ConfigError::new(key, reason)
}

/// A number, its default when it is not written, and its range checked: a
/// value outside it is refused naming the key and the range, never the value
/// beyond what a number says.
fn pick(key: &str, value: Option<u32>, range: limits::Range) -> Result<u32, ConfigError> {
    let (default, min, max) = range;
    match value {
        None => Ok(default),
        Some(v) if (min..=max).contains(&v) => Ok(v),
        Some(_) => Err(err(key, format!("a whole number from {min} to {max}"))),
    }
}

impl Endpoint {
    /// Ties an endpoint's keys together.
    ///
    /// # Errors
    /// The first key that is refused, with what is wrong; never its value.
    pub fn build(name: &str, raw: RawEndpoint) -> Result<Self, ConfigError> {
        let url = raw.url.as_deref().ok_or_else(|| err("url", "required"))?;
        let url = UrlTemplate::parse(url).map_err(|e| err("url", e.to_string()))?;
        let method = raw.method.unwrap_or_default();
        let events = match &raw.events {
            Some(list) => EventSelector::parse(list).map_err(|e| err("events", e.to_string()))?,
            None => EventSelector::default_set(),
        };
        let streams = match &raw.streams {
            Some(list) => StreamSelector::parse(list).map_err(|e| err("streams", e.to_string()))?,
            None => StreamSelector::any(),
        };
        let (body, content_type) = Self::body(&raw, method)?;
        let batch = match (raw.batch_max, raw.batch_wait_ms) {
            (None, None) => None,
            (max, wait) => Some(Batch {
                max: pick("batch.max", max, limits::BATCH_MAX)?,
                wait_ms: pick("batch.wait_ms", wait, limits::BATCH_WAIT_MS)?,
            }),
        };
        if batch.is_some() && !matches!(body, Body::Json) {
            return Err(err("batch", "needs body: json (the batch is a JSON array of envelopes)"));
        }
        let headers = Self::headers(&raw)?;
        for (key, value) in [("secret_env", &raw.secret_env), ("secret_env_next", &raw.secret_env_next)] {
            if value.as_deref().is_some_and(|v| !is_env_name(v)) {
                return Err(err(key, "not the name of an environment variable (letters, digits and _)"));
            }
            if value.as_deref().is_some_and(|v| v.get(..6).is_some_and(|p| p.eq_ignore_ascii_case("whsec_"))) {
                return Err(err(key, "holds a secret, not the name of a variable that holds it"));
            }
        }
        if raw.secret_env_next.is_some() && raw.secret_env.is_none() {
            return Err(err("secret_env_next", "is set without secret_env"));
        }
        let tls = Self::tls(&raw, &url)?;
        let timeout_ms = pick("timeout_ms", raw.timeout_ms, limits::TIMEOUT_MS)?;
        let connect_timeout_ms = pick("connect_timeout_ms", raw.connect_timeout_ms, limits::CONNECT_TIMEOUT_MS)?;
        if connect_timeout_ms > timeout_ms {
            return Err(err("connect_timeout_ms", "is longer than timeout_ms"));
        }
        Ok(Self {
            name: name.to_owned(),
            url,
            method,
            events,
            streams,
            body,
            content_type,
            headers: headers.0,
            headers_env: headers.1,
            secret_env: raw.secret_env,
            secret_env_next: raw.secret_env_next,
            timeout_ms,
            connect_timeout_ms,
            retries: pick("retries", raw.retries, limits::RETRIES)?,
            retry_max_ms: pick("retry_max_ms", raw.retry_max_ms, limits::RETRY_MAX_MS)?,
            retry_window_seconds: pick("retry_window_seconds", raw.retry_window_seconds, limits::RETRY_WINDOW_SECONDS)?,
            concurrency: pick("concurrency", raw.concurrency, limits::CONCURRENCY)?,
            ordered: raw.ordered.unwrap_or(true),
            queue: pick("queue", raw.queue, limits::QUEUE)?,
            on_full: raw.on_full.unwrap_or_default(),
            rate_per_second: pick("rate_per_second", raw.rate_per_second, limits::RATE_PER_SECOND)?,
            batch,
            tls,
            sugar: false,
        })
    }

    fn body(raw: &RawEndpoint, method: Method) -> Result<(Body, Option<String>), ConfigError> {
        let word = raw.body.as_deref().unwrap_or(if method == Method::Get { "none" } else { "json" });
        if method == Method::Get && word != "none" {
            return Err(err("body", "a GET carries no body"));
        }
        if raw.body_template.is_some() != (word == "template") {
            return Err(err(
                if raw.body_template.is_some() { "body_template" } else { "body" },
                "body: template and body_template go together",
            ));
        }
        if let Some(content_type) = &raw.content_type {
            if !content_type_ok(content_type) {
                return Err(err("content_type", "not a media type (type/subtype)"));
            }
            if word == "none" {
                return Err(err("content_type", "there is no body to describe"));
            }
        }
        let (body, default_type) = match word {
            "json" => (Body::Json, "application/json"),
            "form" => (Body::Form, "application/x-www-form-urlencoded"),
            "none" => return Ok((Body::None, None)),
            "template" => {
                let content_type = raw.content_type.as_deref().unwrap_or("text/plain; charset=utf-8");
                let lower = content_type.to_ascii_lowercase();
                let context = if lower.contains("json") {
                    Context::Json
                } else if lower.contains("x-www-form-urlencoded") {
                    Context::Form
                } else {
                    Context::Text
                };
                let text = raw.body_template.as_deref().unwrap_or_default();
                let template = Template::parse(text, context).map_err(|e| err("body_template", e.to_string()))?;
                return Ok((Body::Template(template), Some(content_type.to_owned())));
            }
            _ => return Err(err("body", "one of json, form, none, template")),
        };
        Ok((body, Some(raw.content_type.clone().unwrap_or_else(|| default_type.to_owned()))))
    }

    #[allow(clippy::type_complexity)]
    fn headers(raw: &RawEndpoint) -> Result<(Vec<(String, Template)>, Vec<(String, String)>), ConfigError> {
        if raw.headers.len() + raw.headers_env.len() > MAX_HEADERS {
            return Err(err("headers", format!("at most {MAX_HEADERS} headers, headers_env included")));
        }
        let mut seen = BTreeSet::new();
        let mut written = Vec::new();
        for (name, value) in &raw.headers {
            if let Some(why) = header_name_error(name) {
                return Err(err("headers", why));
            }
            if !seen.insert(name.to_ascii_lowercase()) {
                return Err(err("headers", "a header named twice"));
            }
            if value.len() > MAX_HEADER_VALUE || value.bytes().any(|b| (b < b' ' && b != b'\t') || b == 0x7f) {
                return Err(err("headers", "a header value of at most 1024 bytes with no control character"));
            }
            let template = Template::parse(value, Context::Header).map_err(|e| err("headers", e.to_string()))?;
            written.push((name.clone(), template));
        }
        let mut from_env = Vec::new();
        for (name, variable) in &raw.headers_env {
            if let Some(why) = header_name_error(name) {
                return Err(err("headers_env", why));
            }
            if !seen.insert(name.to_ascii_lowercase()) {
                return Err(err("headers_env", "a header named twice (headers and headers_env together)"));
            }
            if !is_env_name(variable) {
                return Err(err("headers_env", "not the name of an environment variable (letters, digits and _)"));
            }
            from_env.push((name.clone(), variable.clone()));
        }
        Ok((written, from_env))
    }

    fn tls(raw: &RawEndpoint, url: &UrlTemplate) -> Result<Tls, ConfigError> {
        let insecure = raw.tls_insecure.unwrap_or(false);
        let any = raw.tls_ca_file.is_some() || raw.tls_pin_sha256.is_some() || raw.tls_insecure.is_some();
        if any && !url.shown().is_https() {
            return Err(err("tls", "applies to https addresses only"));
        }
        if insecure && (raw.tls_ca_file.is_some() || raw.tls_pin_sha256.is_some()) {
            return Err(err("tls.insecure", "excludes ca_file and pin_sha256: they verify, it does not"));
        }
        let pin = match &raw.tls_pin_sha256 {
            Some(text) => {
                Some(parse_pin(text).ok_or_else(|| err("tls.pin_sha256", "32 bytes of hex, with or without colons"))?)
            }
            None => None,
        };
        if raw.tls_ca_file.as_deref().is_some_and(|f| f.is_empty() || f.len() > 4096 || f.contains('\0')) {
            return Err(err("tls.ca_file", "not a path"));
        }
        Ok(Tls { ca_file: raw.tls_ca_file.clone(), pin_sha256: pin, insecure })
    }
}

#[cfg(test)]
#[path = "config_tests.rs"]
mod tests;
