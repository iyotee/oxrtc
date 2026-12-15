//! `metrics:` (F21O3, D166): the Prometheus page, where it is served and who
//! may read it.
//!
//! MediaMTX 1.21.3 has `metrics: no`, `metricsAddress` (`:9998`) and
//! `metricsAllowOrigins`; its default internal user lets a loopback caller
//! read the page with no credential (measured, and read in `conf.go`).
//! go2rtc 1.9.15 has no metrics route (`GET /metrics` is `404`). oxrtc's
//! section is off, has a scrape-only credential of its own, and is never open
//! unless the file says `allow_unauthenticated: true`, loopback included.

use serde_norway::Value;

use super::ConfigError;
use super::always_keys::{flag, number};
use super::yaml::{invalid, optional, scalar};
use crate::Auth;
use crate::origins::OriginPolicy;

/// The default of `metrics.max_series`.
pub const DEFAULT_MAX_SERIES: usize = 20_000;

/// The most `metrics.max_series` takes.
pub const MAX_SERIES: usize = 200_000;

/// The default of `metrics.cache_ms`.
pub const DEFAULT_CACHE_MS: u64 = 250;

/// The most `metrics.cache_ms` takes: a minute.
pub const MAX_CACHE_MS: u64 = 60_000;

/// The longest `metrics.path`.
pub const MAX_PATH_BYTES: usize = 128;

/// The keys of the section, for the documentation test.
pub const METRICS_KEYS: [&str; 13] = [
    "enabled",
    "listen",
    "path",
    "username",
    "password",
    "token",
    "allow_unauthenticated",
    "compat",
    "sessions",
    "max_series",
    "cache_ms",
    "origin",
    "gzip",
];

/// The first segments a metrics path may not take: they are other routes of
/// the API's listener.
const RESERVED: [&str; 5] = ["api", "debug", "static", "v3", "login"];

/// `metrics:`.
#[derive(Clone, PartialEq, Eq)]
pub struct MetricsSection {
    /// `metrics.enabled` (default `false`): whether the page exists.
    pub enabled: bool,
    /// `metrics.listen`: empty, the page is on the API's own listener at
    /// `path`; an address, a listener of its own (MediaMTX's
    /// `metricsAddress`) that serves it and nothing else.
    pub listen: String,
    /// `metrics.path` (default `/metrics`).
    pub path: String,
    /// `metrics.username`: HTTP Basic, with `password`.
    pub username: Option<String>,
    /// `metrics.password`.
    pub password: Option<String>,
    /// `metrics.token`: a bearer token that reads the page and nothing else.
    pub token: Option<String>,
    /// `metrics.allow_unauthenticated` (default `false`): the explicit
    /// opt-in to a page without a credential.
    pub allow_unauthenticated: bool,
    /// `metrics.compat` (default `true`): MediaMTX's families, with its names.
    pub compat: bool,
    /// `metrics.sessions` (default `true`): the per-session series of
    /// MediaMTX's families (bounded by `max_series`).
    pub sessions: bool,
    /// `metrics.max_series` (1 to 200,000, default 20,000).
    pub max_series: usize,
    /// `metrics.cache_ms` (0 to 60,000, default 250): scrapes within it
    /// share one render.
    pub cache_ms: u64,
    /// `metrics.origin`: the pages of other origins that may read it
    /// (MediaMTX's `metricsAllowOrigins`); the default lets none.
    pub origin: OriginPolicy,
    /// `metrics.gzip` (default `true`): a page is compressed for a reader
    /// that accepts it.
    pub gzip: bool,
}

impl Default for MetricsSection {
    fn default() -> Self {
        Self {
            enabled: false,
            listen: String::new(),
            path: "/metrics".to_owned(),
            username: None,
            password: None,
            token: None,
            allow_unauthenticated: false,
            compat: true,
            sessions: true,
            max_series: DEFAULT_MAX_SERIES,
            cache_ms: DEFAULT_CACHE_MS,
            origin: OriginPolicy::SameHost,
            gzip: true,
        }
    }
}

impl std::fmt::Debug for MetricsSection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MetricsSection")
            .field("enabled", &self.enabled)
            .field("listen", &self.listen)
            .field("path", &self.path)
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| "***"))
            .field("token", &self.token.as_ref().map(|_| "***"))
            .field("allow_unauthenticated", &self.allow_unauthenticated)
            .field("compat", &self.compat)
            .field("sessions", &self.sessions)
            .field("max_series", &self.max_series)
            .field("cache_ms", &self.cache_ms)
            .field("origin", &self.origin)
            .field("gzip", &self.gzip)
            .finish()
    }
}

impl MetricsSection {
    /// Who may read the page: `None` when the section is off. Refuses a
    /// half credential, and a page with no credential at all unless
    /// `allow_unauthenticated` is set.
    pub fn auth(&self) -> Result<Option<Auth>, ConfigError> {
        super::own_auth::Own {
            section: "metrics",
            enabled: self.enabled,
            token: self.token.as_ref(),
            username: self.username.as_ref(),
            password: self.password.as_ref(),
            allow_unauthenticated: self.allow_unauthenticated,
        }
        .auth()
    }
}

/// `metrics.path`: absolute, short, made of what a URL path takes without
/// escaping, not empty, and not another route of the API's listener.
fn path_of(value: &Value, path: &str) -> Result<String, ConfigError> {
    let expected =
        "a path such as /metrics: it holds letters, digits, - _ . and /, and is not an API route";
    let Some(text) = scalar(value, path)?.map(|t| t.trim().to_owned()).filter(|t| !t.is_empty()) else {
        return Ok("/metrics".to_owned());
    };
    // `path: prom` is `/prom`: the slash is the one thing a file forgets.
    let text = if text.starts_with('/') { text } else { format!("/{text}") };
    let plain = text.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.'));
    let first = text.strip_prefix('/').and_then(|rest| rest.split('/').next()).unwrap_or("");
    if !text.starts_with('/')
        || text.len() > MAX_PATH_BYTES
        || text.len() < 2
        || text.ends_with('/')
        || text.contains("//")
        || text.contains("/.")
        || !plain
        || RESERVED.contains(&first)
    {
        return Err(invalid(path, expected));
    }
    Ok(text)
}

pub(super) fn key(section: &mut MetricsSection, key: &str, value: &Value, path: &str) -> Result<bool, ConfigError> {
    match key {
        "enabled" => section.enabled = flag(value, path)?.unwrap_or(false),
        "listen" => section.listen = scalar(value, path)?.map(|l| l.trim().to_owned()).unwrap_or_default(),
        "path" => section.path = path_of(value, path)?,
        "username" => section.username = optional(value, path)?,
        "password" => section.password = optional(value, path)?,
        "token" => section.token = optional(value, path)?,
        "allow_unauthenticated" => section.allow_unauthenticated = flag(value, path)?.unwrap_or(false),
        "compat" => section.compat = flag(value, path)?.unwrap_or(true),
        "sessions" => section.sessions = flag(value, path)?.unwrap_or(true),
        "max_series" => {
            section.max_series = number(value, path, 1, MAX_SERIES as u32)?.map_or(DEFAULT_MAX_SERIES, |n| n as usize)
        }
        "cache_ms" => {
            section.cache_ms = number(value, path, 0, MAX_CACHE_MS as u32)?.map_or(DEFAULT_CACHE_MS, u64::from)
        }
        "origin" => section.origin = super::origins::origin(value, path)?,
        "gzip" => section.gzip = flag(value, path)?.unwrap_or(true),
        _ => return Ok(false),
    }
    Ok(true)
}

#[cfg(test)]
#[path = "metrics_tests.rs"]
mod tests;
