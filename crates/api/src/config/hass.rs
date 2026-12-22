//! `hass:` (go2rtc's key, extended): the Home Assistant instance the `hass:`
//! sources talk to, and the bounds of the client.
//!
//! go2rtc 1.9.15 reads `hass: {config: <Home Assistant config directory>}`
//! and nothing else (every other part of its client is fixed: no timeout, no
//! ping, `ws://` only, no TLS); this section reads that key as it is and
//! adds what a client of a real installation needs. MediaMTX 1.21.3 has no
//! Home Assistant support at all.
//!
//! The section holds the file's text, ranges checked; the binary builds the
//! client's settings from it (`oxrtc_hass::Settings`). An error names the key
//! and never the value: the token is a credential.

use oxrtc_core::{Secret, SourceSpec};
use serde_norway::Value;

use super::ConfigError;
use super::yaml::{bounded, optional, scalar};

/// `hass.auth_attempts`: wrong logins sent before the token is held back.
pub const MAX_HASS_AUTH_ATTEMPTS: usize = 10;
/// `hass.max_connections`: instances held at once.
pub const MAX_HASS_CONNECTIONS: usize = 64;
/// `hass.max_sessions`: WebRTC sessions through Home Assistant at once.
pub const MAX_HASS_SESSIONS: usize = 256;
/// `hass.connect_timeout_ms` and `hass.command_timeout_ms`: two minutes.
pub const MAX_HASS_TIMEOUT_MS: usize = 120_000;
/// `hass.max_message_mib`.
pub const MAX_HASS_MESSAGE_MIB: usize = 256;
/// `hass.refresh_s`: a day.
pub const MAX_HASS_REFRESH_S: usize = 86_400;
/// `hass.entities`: most entries.
pub const MAX_HASS_ENTITIES: usize = 512;
/// Longest `hass.url`, `hass.token` or path taken.
const MAX_TEXT: usize = 4096;
/// The values `hass.mode` takes.
pub const HASS_MODES: [&str; 5] = ["auto", "webrtc", "hls", "mjpeg", "snapshot"];

/// `hass:`; `None` is the default of the key.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct HassSection {
    /// `hass.config`: Home Assistant's configuration directory (go2rtc's key).
    pub config: Option<String>,
    /// `hass.url`: `http://host:8123` or `https://host`.
    pub url: Option<String>,
    /// `hass.token`: a long-lived access token. Never printed.
    pub token: Option<Secret>,
    /// `hass.token_file`: a file holding the token (read when the client starts).
    pub token_file: Option<String>,
    /// `hass.supervisor`: reach Home Assistant through the Supervisor (the add-on).
    pub supervisor: Option<bool>,
    /// `hass.supervisor_url`: where the Supervisor is (`http://supervisor`).
    pub supervisor_url: Option<String>,
    /// `hass.verify`: check the certificate of an `https://` instance.
    pub verify: Option<bool>,
    /// `hass.ca_file`: a PEM file of certificates trusted besides the system's.
    pub ca_file: Option<String>,
    /// `hass.mode`: how a camera is fetched when a source does not say.
    pub mode: Option<String>,
    /// `hass.refresh_s`: how often the camera listing is read again.
    pub refresh_s: Option<usize>,
    /// `hass.auth_attempts`: how many times a refused token is sent (3).
    pub auth_attempts: Option<usize>,
    /// `hass.max_connections`.
    pub max_connections: Option<usize>,
    /// `hass.max_sessions`.
    pub max_sessions: Option<usize>,
    /// `hass.connect_timeout_ms`.
    pub connect_timeout_ms: Option<usize>,
    /// `hass.command_timeout_ms`.
    pub command_timeout_ms: Option<usize>,
    /// `hass.max_message_mib`.
    pub max_message_mib: Option<usize>,
    /// `hass.entities`: a camera's name and the source that serves it.
    pub entities: Vec<(String, String)>,
}

impl std::fmt::Debug for HassSection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let entities: Vec<(&str, String)> =
            self.entities.iter().map(|(n, s)| (n.as_str(), oxrtc_core::spec::redact(s))).collect();
        f.debug_struct("HassSection")
            .field("config", &self.config)
            .field("url", &self.url)
            .field("token", &self.token)
            .field("token_file", &self.token_file)
            .field("supervisor", &self.supervisor)
            .field("supervisor_url", &self.supervisor_url)
            .field("verify", &self.verify)
            .field("ca_file", &self.ca_file)
            .field("mode", &self.mode)
            .field("refresh_s", &self.refresh_s)
            .field("auth_attempts", &self.auth_attempts)
            .field("max_connections", &self.max_connections)
            .field("max_sessions", &self.max_sessions)
            .field("connect_timeout_ms", &self.connect_timeout_ms)
            .field("command_timeout_ms", &self.command_timeout_ms)
            .field("max_message_mib", &self.max_message_mib)
            .field("entities", &entities)
            .finish()
    }
}

/// Every key of `hass:`, in the order the documents list them.
pub const HASS_KEYS: [&str; 17] = [
    "config",
    "url",
    "token",
    "token_file",
    "supervisor",
    "supervisor_url",
    "verify",
    "ca_file",
    "mode",
    "refresh_s",
    "auth_attempts",
    "max_connections",
    "max_sessions",
    "connect_timeout_ms",
    "command_timeout_ms",
    "max_message_mib",
    "entities",
];

fn invalid(path: &str, expected: &str) -> ConfigError {
    ConfigError::Invalid(format!("{path}: expected {expected}"))
}

/// A text of at most [`MAX_TEXT`] characters without a control character.
fn text(value: &Value, path: &str, what: &str) -> Result<Option<String>, ConfigError> {
    match optional(value, path)? {
        Some(t) if t.chars().count() > MAX_TEXT || t.chars().any(char::is_control) => Err(invalid(path, what)),
        other => Ok(other),
    }
}

fn url(value: &Value, path: &str) -> Result<Option<String>, ConfigError> {
    let Some(url) = text(value, path, "an http:// or https:// address")? else { return Ok(None) };
    let lower = url.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://"))
        || url.contains(['?', '#', '@'])
        || url.contains(char::is_whitespace)
    {
        return Err(invalid(path, "an http:// or https:// address with no user, query or fragment"));
    }
    Ok(Some(url))
}

fn boolean(value: &Value, path: &str) -> Result<Option<bool>, ConfigError> {
    match value {
        Value::Null => Ok(None),
        Value::Bool(b) => Ok(Some(*b)),
        _ => Err(invalid(path, "true or false")),
    }
}

fn mode(value: &Value, path: &str) -> Result<Option<String>, ConfigError> {
    match optional(value, path)? {
        Some(m) if !HASS_MODES.contains(&m.as_str()) => Err(invalid(path, "auto, webrtc, hls, mjpeg or snapshot")),
        other => Ok(other),
    }
}

fn entities(value: &Value, path: &str) -> Result<Vec<(String, String)>, ConfigError> {
    let map = match value {
        Value::Null => return Ok(Vec::new()),
        Value::Mapping(map) => map,
        _ => return Err(invalid(path, "a map of camera names to sources")),
    };
    if map.len() > MAX_HASS_ENTITIES {
        return Err(invalid(path, &format!("at most {MAX_HASS_ENTITIES} entries")));
    }
    let mut out = Vec::new();
    for (name, source) in map {
        let name =
            name.as_str().filter(|n| !n.is_empty() && n.chars().count() <= 128 && !n.chars().any(char::is_control));
        let name = name.ok_or_else(|| invalid(path, "camera names of 1 to 128 characters"))?;
        let entry = format!("{path}.{name}");
        let source = scalar(source, &entry)?.ok_or_else(|| invalid(&entry, "a source"))?;
        if SourceSpec::parse(&source).is_err() {
            return Err(invalid(&entry, "a valid source"));
        }
        out.push((name.to_owned(), source));
    }
    Ok(out)
}

/// Reads `hass.<key>` into `hass`; whether it is one of its keys.
pub(super) fn key(hass: &mut HassSection, key: &str, value: &Value, path: &str) -> Result<bool, ConfigError> {
    match key {
        "config" => hass.config = text(value, path, "a directory path")?,
        "url" => hass.url = url(value, path)?,
        "token" => hass.token = text(value, path, "a token of up to 4096 characters")?.map(Secret::new),
        "token_file" => hass.token_file = text(value, path, "a file path")?,
        "supervisor" => hass.supervisor = boolean(value, path)?,
        "supervisor_url" => hass.supervisor_url = url(value, path)?,
        "verify" => hass.verify = boolean(value, path)?,
        "ca_file" => hass.ca_file = text(value, path, "a file path")?,
        "mode" => hass.mode = mode(value, path)?,
        "refresh_s" => hass.refresh_s = bounded(value, path, MAX_HASS_REFRESH_S)?,
        "auth_attempts" => hass.auth_attempts = bounded(value, path, MAX_HASS_AUTH_ATTEMPTS)?,
        "max_connections" => hass.max_connections = bounded(value, path, MAX_HASS_CONNECTIONS)?,
        "max_sessions" => hass.max_sessions = bounded(value, path, MAX_HASS_SESSIONS)?,
        "connect_timeout_ms" => hass.connect_timeout_ms = bounded(value, path, MAX_HASS_TIMEOUT_MS)?,
        "command_timeout_ms" => hass.command_timeout_ms = bounded(value, path, MAX_HASS_TIMEOUT_MS)?,
        "max_message_mib" => hass.max_message_mib = bounded(value, path, MAX_HASS_MESSAGE_MIB)?,
        "entities" => hass.entities = entities(value, path)?,
        _ => return Ok(false),
    }
    Ok(true)
}

#[cfg(test)]
#[path = "hass_tests.rs"]
mod tests;
