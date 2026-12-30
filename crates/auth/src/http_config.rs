//! `auth.http` (F20X4): MediaMTX's `authHTTPAddress`, `authHTTPFingerprint` and
//! `authHTTPExclude` under their oxrtc names, and the bounds oxrtc adds. Every
//! refusal names the key and never the value: the URL and the headers may hold
//! secrets.

use std::fmt;
use std::time::Duration;

use serde_norway::Value;

use crate::config::{AuthSection, ConfigError, boolean, only_keys, permissions, printable, text, uint};
use crate::pattern::RegexBudget;
use crate::permission::{MAX_PERMISSIONS, Permission, Rules};
use crate::transport::Pin;

const KEYS: [&str; 10] = [
    "url",
    "fingerprint",
    "exclude",
    "timeout_ms",
    "headers",
    "cache_ttl_ms",
    "deny_cache_ttl_ms",
    "max_in_flight",
    "ask_without_credentials",
    "extended",
];
const MAX_URL_BYTES: usize = 2048;
const MAX_HEADERS: usize = 16;
const MAX_HEADER_BYTES: usize = 4096;
const MAX_CACHE_MS: u64 = 3_600_000;
/// Headers the transport writes itself.
const OWN_HEADERS: [&str; 6] =
    ["host", "content-length", "content-type", "connection", "user-agent", "transfer-encoding"];

/// How the backend is asked.
pub struct HttpBackendConfig {
    /// `url`: `http` or `https`.
    pub url: String,
    /// `fingerprint`: the SHA-256 of the backend's certificate.
    pub pin: Option<Pin>,
    /// `exclude`: what is let through without asking.
    pub exclude: Rules,
    /// `timeout_ms`: the most one question may take, its queueing included.
    pub timeout: Duration,
    /// `headers`: sent with every question.
    pub headers: Vec<(String, String)>,
    /// `cache_ttl_ms`: how long an allowed answer is reused (zero: never).
    pub cache_ttl: Duration,
    /// `deny_cache_ttl_ms`: how long a refusal is reused (zero: never).
    pub deny_cache_ttl: Duration,
    /// `max_in_flight`: questions the backend sees at once.
    pub max_in_flight: usize,
    /// `ask_without_credentials`: ask the backend about a request that carries
    /// none, as MediaMTX does.
    pub ask_without_credentials: bool,
    /// `extended`: add `listener`, `secure`, `host`, `forwardedFor`.
    pub extended: bool,
}

impl HttpBackendConfig {
    /// The defaults for a backend at `url`.
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            pin: None,
            exclude: Rules::new(Vec::new()),
            timeout: Duration::from_secs(10),
            headers: Vec::new(),
            cache_ttl: Duration::ZERO,
            deny_cache_ttl: Duration::ZERO,
            max_in_flight: 32,
            ask_without_credentials: true,
            extended: false,
        }
    }

    /// The `auth.http` mapping of `section`.
    pub fn from_section(section: &AuthSection) -> Result<Self, ConfigError> {
        match section.other.get("http") {
            Some(value) => Self::parse(value),
            None => Err(refused("auth.http.url", "is required by method http")),
        }
    }

    fn parse(value: &Value) -> Result<Self, ConfigError> {
        let Some(map) = value.as_mapping() else { return Err(refused("auth.http", "must be a mapping")) };
        only_keys("auth.http", map, &KEYS)?;
        let url = map.get("url").map_or_else(|| Ok(String::new()), |v| text("auth.http.url", v, MAX_URL_BYTES))?;
        check_url(&url)?;
        let mut config = Self::new(url);
        if let Some(value) = map.get("fingerprint") {
            let written = text("auth.http.fingerprint", value, 128)?;
            if !written.trim().is_empty() {
                let pin = Pin::parse(&written).map_err(|error| refused("auth.http.fingerprint", error.to_string()))?;
                if !config.is_https() {
                    return Err(refused("auth.http.fingerprint", "needs an https url"));
                }
                config.pin = Some(pin);
            }
        }
        if let Some(value) = map.get("exclude") {
            config.exclude = exclude(value)?;
        }
        if let Some(value) = map.get("timeout_ms") {
            config.timeout = Duration::from_millis(uint("auth.http.timeout_ms", value, 100, 60_000)?);
        }
        if let Some(value) = map.get("headers") {
            config.headers = headers(value)?;
        }
        if let Some(value) = map.get("cache_ttl_ms") {
            config.cache_ttl = Duration::from_millis(uint("auth.http.cache_ttl_ms", value, 0, MAX_CACHE_MS)?);
        }
        if let Some(value) = map.get("deny_cache_ttl_ms") {
            config.deny_cache_ttl = Duration::from_millis(uint("auth.http.deny_cache_ttl_ms", value, 0, MAX_CACHE_MS)?);
        }
        if let Some(value) = map.get("max_in_flight") {
            let n = uint("auth.http.max_in_flight", value, 1, 256)?;
            config.max_in_flight = usize::try_from(n).unwrap_or(256);
        }
        if let Some(value) = map.get("ask_without_credentials") {
            config.ask_without_credentials = boolean("auth.http.ask_without_credentials", value)?;
        }
        if let Some(value) = map.get("extended") {
            config.extended = boolean("auth.http.extended", value)?;
        }
        Ok(config)
    }

    fn is_https(&self) -> bool {
        self.url.get(..8).is_some_and(|scheme| scheme.eq_ignore_ascii_case("https://"))
    }

    /// What the start-up log should say about this backend.
    pub fn warnings(&self) -> Vec<String> {
        let host = self.url.split_once("://").map_or("", |(_, rest)| rest);
        let host = host.split(['/', '?']).next().unwrap_or_default();
        let host = match host.strip_prefix('[') {
            Some(v6) => v6.split(']').next().unwrap_or_default(),
            None => host.rsplit_once(':').map_or(host, |(name, _)| name),
        };
        let loopback =
            host.eq_ignore_ascii_case("localhost") || host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback());
        if self.is_https() || loopback {
            Vec::new()
        } else {
            vec!["auth: the http backend is reached over http:// beyond this machine: every client's password and token cross the network in clear (use https, with auth.http.fingerprint for a self-signed certificate)".to_owned()]
        }
    }
}

impl fmt::Debug for HttpBackendConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpBackendConfig")
            .field("timeout", &self.timeout)
            .field("max_in_flight", &self.max_in_flight)
            .field("pinned", &self.pin.is_some())
            .finish_non_exhaustive()
    }
}

fn refused(key: &str, problem: impl Into<String>) -> ConfigError {
    ConfigError { key: key.to_owned(), problem: problem.into() }
}

fn check_url(url: &str) -> Result<(), ConfigError> {
    let lower = url.to_ascii_lowercase();
    let Some(rest) = lower.strip_prefix("http://").or_else(|| lower.strip_prefix("https://")) else {
        return Err(refused("auth.http.url", "must be an http or https URL"));
    };
    let authority = rest.split(['/', '?']).next().unwrap_or_default();
    if authority.is_empty() || authority.starts_with(':') {
        return Err(refused("auth.http.url", "names no host"));
    }
    if authority.contains('@') {
        return Err(refused("auth.http.url", "holds a user: send a secret in auth.http.headers"));
    }
    if !url.bytes().all(|b| b.is_ascii_graphic() && b != b'\\' && b != b'#') {
        return Err(refused("auth.http.url", "holds a space, a control character, a `#` or a backslash"));
    }
    Ok(())
}

fn exclude(value: &Value) -> Result<Rules, ConfigError> {
    if value.is_null() {
        return Ok(Rules::new(Vec::new()));
    }
    let specs = permissions("auth.http.exclude", value)?;
    if specs.len() > MAX_PERMISSIONS {
        return Err(refused("auth.http.exclude", format!("holds more than {MAX_PERMISSIONS} entries")));
    }
    let mut budget = RegexBudget::new();
    let mut rules = Vec::with_capacity(specs.len());
    for (index, spec) in specs.iter().enumerate() {
        let rule = Permission::build(spec, &mut budget)
            .map_err(|error| refused(&format!("auth.http.exclude[{index}]"), error.to_string()))?;
        rules.push(rule);
    }
    Ok(Rules::new(rules))
}

fn headers(value: &Value) -> Result<Vec<(String, String)>, ConfigError> {
    if value.is_null() {
        return Ok(Vec::new());
    }
    let Some(map) = value.as_mapping() else { return Err(refused("auth.http.headers", "must be a mapping")) };
    if map.len() > MAX_HEADERS {
        return Err(refused("auth.http.headers", format!("holds more than {MAX_HEADERS} headers")));
    }
    map.iter()
        .map(|(name, value)| {
            let token = |b: u8| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b);
            let Some(name) = name.as_str().filter(|n| !n.is_empty() && n.len() <= 128 && n.bytes().all(token)) else {
                return Err(refused("auth.http.headers", "a name is not a header name"));
            };
            let key = format!("auth.http.headers.{}", printable(name));
            if OWN_HEADERS.iter().any(|own| name.eq_ignore_ascii_case(own)) {
                return Err(refused(&key, "is a header oxrtc sets itself"));
            }
            let value = text(&key, value, MAX_HEADER_BYTES)?;
            if !value.bytes().all(|b| b == b'\t' || (b' '..=b'~').contains(&b)) {
                return Err(refused(&key, "holds a character a header cannot"));
            }
            Ok((name.to_owned(), value))
        })
        .collect()
}

#[cfg(test)]
#[path = "http_config_tests.rs"]
mod tests;
