//! Walks the YAML tree into a [`Config`], warning about unknown keys.
//!
//! Errors name the key, never its value: a value may be a source with a
//! camera password in it.

use std::path::PathBuf;

use serde_norway::{Mapping, Value};

use super::{
    ApiConfig, Config, ConfigError, FfmpegSection, HlsSection, IceServer, LogSection, MAX_DYNAMIC_STREAMS, MAX_MIB,
    MAX_RTSP_CREDENTIAL_BYTES, MAX_SECONDS, MAX_SOUND_LAG_MS, MAX_STALL_HOLD_MS, QueueLimits, RtspSection,
    WebRtcSection,
};

/// Longest key name repeated in a warning.
const MAX_KEY_SHOWN: usize = 64;

struct Walker {
    warnings: Vec<String>,
}

pub(super) fn invalid(path: &str, expected: &str) -> ConfigError {
    ConfigError::Invalid(format!("{path}: expected {expected}"))
}

fn shown(key: &str) -> String {
    key.chars().take(MAX_KEY_SHOWN).collect()
}

/// A mapping, or `None` for an empty (null) value.
fn mapping<'a>(value: &'a Value, path: &str) -> Result<Option<&'a Mapping>, ConfigError> {
    match value {
        Value::Null => Ok(None),
        Value::Mapping(m) => Ok(Some(m)),
        _ => Err(invalid(path, "a map")),
    }
}

/// A scalar as text, or `None` for an empty value.
pub(super) fn scalar(value: &Value, path: &str) -> Result<Option<String>, ConfigError> {
    match value {
        Value::Null => Ok(None),
        Value::String(s) => Ok(Some(s.clone())),
        Value::Number(n) => Ok(Some(n.to_string())),
        Value::Bool(b) => Ok(Some(b.to_string())),
        _ => Err(invalid(path, "a string")),
    }
}

/// A non-empty string, or `None` for an empty or blank value.
pub(super) fn optional(value: &Value, path: &str) -> Result<Option<String>, ConfigError> {
    Ok(scalar(value, path)?.filter(|s| !s.is_empty()))
}

/// A count of at least 1, or `None` for an empty value (the default).
pub(super) fn count(value: &Value, path: &str) -> Result<Option<usize>, ConfigError> {
    match value {
        Value::Null => Ok(None),
        Value::Number(n) => match n.as_u64().and_then(|n| usize::try_from(n).ok()) {
            Some(n) if n >= 1 => Ok(Some(n)),
            _ => Err(invalid(path, "a whole number of at least 1")),
        },
        _ => Err(invalid(path, "a whole number of at least 1")),
    }
}

/// A whole number from `min` to `max`, or `None` for an empty value (the default).
pub(super) fn ranged(value: &Value, path: &str, min: u64, max: u64) -> Result<Option<u64>, ConfigError> {
    let expected = || invalid(path, &format!("a whole number from {min} to {max}"));
    match value {
        Value::Null => Ok(None),
        Value::Number(n) => match n.as_u64() {
            Some(n) if (min..=max).contains(&n) => Ok(Some(n)),
            _ => Err(expected()),
        },
        _ => Err(expected()),
    }
}

/// A count from 1 to `max`, or `None` for an empty value (the default).
pub(super) fn bounded(value: &Value, path: &str, max: usize) -> Result<Option<usize>, ConfigError> {
    let expected = || invalid(path, &format!("a whole number from 1 to {max}"));
    match value {
        Value::Null => Ok(None),
        Value::Number(n) => match n.as_u64().and_then(|n| usize::try_from(n).ok()) {
            Some(n) if (1..=max).contains(&n) => Ok(Some(n)),
            _ => Err(expected()),
        },
        _ => Err(expected()),
    }
}

/// The longest idle grace (`api.idle_grace_ms`, `api.transcode_idle_grace_ms`): an hour.
const MAX_GRACE_MS: u64 = 3_600_000;

/// An idle grace in milliseconds, from 0 (stopped with its last consumer) to
/// an hour, or `None` for an empty value (the default).
pub(super) fn grace(value: &Value, path: &str) -> Result<Option<u64>, ConfigError> {
    let expected = || invalid(path, &format!("a whole number from 0 to {MAX_GRACE_MS}"));
    match value {
        Value::Null => Ok(None),
        Value::Number(n) => n.as_u64().filter(|ms| *ms <= MAX_GRACE_MS).map(Some).ok_or_else(expected),
        _ => Err(expected()),
    }
}

/// `api.max_dynamic_streams`: from 0 (no name that is not written) to
/// [`MAX_DYNAMIC_STREAMS`], or `None` for an empty value (the default).
fn dynamic_streams(value: &Value, path: &str) -> Result<Option<usize>, ConfigError> {
    let expected = || invalid(path, &format!("a whole number from 0 to {MAX_DYNAMIC_STREAMS}"));
    match value {
        Value::Null => Ok(None),
        Value::Number(n) => n
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .filter(|n| *n <= MAX_DYNAMIC_STREAMS)
            .map(Some)
            .ok_or_else(expected),
        _ => Err(expected()),
    }
}

/// The longest `webrtc.pull_*_timeout_ms` takes: ten minutes.
const MAX_PULL_TIMEOUT_MS: u64 = 600_000;

/// A pulled session's phase timeout in milliseconds, from 1 to ten minutes,
/// or `None` for an empty value (the default).
fn pull_timeout(value: &Value, path: &str) -> Result<Option<u64>, ConfigError> {
    let expected = || invalid(path, &format!("a whole number of milliseconds from 1 to {MAX_PULL_TIMEOUT_MS}"));
    match value {
        Value::Null => Ok(None),
        Value::Number(n) => {
            n.as_u64().filter(|ms| (1..=MAX_PULL_TIMEOUT_MS).contains(ms)).map(Some).ok_or_else(expected)
        }
        _ => Err(expected()),
    }
}

/// The most `webrtc.publish_max_mbps` takes: 100 Gbit/s, far past any link.
const MAX_PUBLISH_MBPS: u32 = 100_000;

/// `webrtc.publish_max_mbps`: whole megabits a second, 0 for no limit.
fn publish_mbps(value: &Value) -> Result<Option<u32>, ConfigError> {
    let expected =
        || invalid("webrtc.publish_max_mbps", &format!("a whole number of megabits from 0 to {MAX_PUBLISH_MBPS}"));
    match value {
        Value::Null => Ok(None),
        Value::Number(n) => n
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| *n <= MAX_PUBLISH_MBPS)
            .map(Some)
            .ok_or_else(expected),
        _ => Err(expected()),
    }
}

/// The longest `webrtc.max_sound_late_ms` takes: a minute.
const MAX_SOUND_LATE_MS: u64 = 60_000;

/// `webrtc.max_sound_late_ms`: milliseconds from 0 (no bound) to a minute,
/// or `None` for an empty value (the default).
fn sound_late(value: &Value) -> Result<Option<u64>, ConfigError> {
    let expected = || invalid("webrtc.max_sound_late_ms", &format!("a whole number from 0 to {MAX_SOUND_LATE_MS}"));
    match value {
        Value::Null => Ok(None),
        Value::Number(n) => n.as_u64().filter(|ms| *ms <= MAX_SOUND_LATE_MS).map(Some).ok_or_else(expected),
        _ => Err(expected()),
    }
}

/// `webrtc.sound_lag_ms`: milliseconds from 0 (the sound dated when it
/// arrived) to [`MAX_SOUND_LAG_MS`], or `None` for an empty value (the
/// default).
fn sound_lag(value: &Value) -> Result<Option<u64>, ConfigError> {
    let expected = || invalid("webrtc.sound_lag_ms", &format!("a whole number from 0 to {MAX_SOUND_LAG_MS}"));
    match value {
        Value::Null => Ok(None),
        Value::Number(n) => n.as_u64().filter(|ms| *ms <= MAX_SOUND_LAG_MS).map(Some).ok_or_else(expected),
        _ => Err(expected()),
    }
}

/// `webrtc.stall_hold_ms`: milliseconds from 0 (never held) to
/// [`MAX_STALL_HOLD_MS`], or `None` for an empty value (the default).
fn stall_hold(value: &Value) -> Result<Option<u64>, ConfigError> {
    let expected = || invalid("webrtc.stall_hold_ms", &format!("a whole number from 0 to {MAX_STALL_HOLD_MS}"));
    match value {
        Value::Null => Ok(None),
        Value::Number(n) => n.as_u64().filter(|ms| *ms <= MAX_STALL_HOLD_MS).map(Some).ok_or_else(expected),
        _ => Err(expected()),
    }
}

/// A consumer queue's key (`queue_max_mib`, `queue_max_seconds`), or
/// `Ok(false)` for a key that is not one.
pub(super) fn queue_key(queue: &mut QueueLimits, key: &str, value: &Value, path: &str) -> Result<bool, ConfigError> {
    match key {
        "queue_max_mib" => queue.max_mib = bounded(value, path, MAX_MIB)?,
        "queue_max_seconds" => queue.max_seconds = bounded(value, path, MAX_SECONDS)?,
        _ => return Ok(false),
    }
    Ok(true)
}

/// A string or a list of strings (flow or block style).
pub(super) fn string_list(value: &Value, path: &str) -> Result<Vec<String>, ConfigError> {
    match value {
        Value::Sequence(items) => {
            items.iter().enumerate().filter_map(|(i, item)| scalar(item, &format!("{path}[{i}]")).transpose()).collect()
        }
        other => Ok(scalar(other, path)?.into_iter().collect()),
    }
}

/// Both halves or none, and a user name Basic can carry. Values are never echoed.
fn rtsp_credential(rtsp: &RtspSection) -> Result<(), ConfigError> {
    let (user, password) = match (&rtsp.username, &rtsp.password) {
        (None, None) => return Ok(()),
        (Some(user), Some(password)) => (user, password),
        (Some(_), None) => return Err(ConfigError::Invalid("rtsp.username is set without rtsp.password".into())),
        (None, Some(_)) => return Err(ConfigError::Invalid("rtsp.password is set without rtsp.username".into())),
    };
    if user.contains(':') {
        return Err(ConfigError::Invalid("rtsp.username: a ':' cannot be in it (HTTP Basic cannot carry one)".into()));
    }
    if user.len() > MAX_RTSP_CREDENTIAL_BYTES || password.len() > MAX_RTSP_CREDENTIAL_BYTES {
        return Err(ConfigError::Invalid(format!(
            "rtsp.username and rtsp.password: at most {MAX_RTSP_CREDENTIAL_BYTES} bytes each"
        )));
    }
    Ok(())
}

impl Walker {
    fn warn_unknown(&mut self, path: &str, key: &str) {
        self.warnings.push(format!("unknown key {path}{} ignored", shown(key)));
    }

    /// The entries of a section with string keys; other keys are warned about.
    fn entries<'a>(&mut self, section: Option<&'a Mapping>, path: &str) -> Vec<(&'a str, &'a Value)> {
        let mut out = Vec::new();
        for (key, value) in section.into_iter().flatten() {
            match key.as_str() {
                Some(k) => out.push((k, value)),
                None => self.warnings.push(format!("non-string key in {path} ignored")),
            }
        }
        out
    }

    fn api(&mut self, value: &Value) -> Result<ApiConfig, ConfigError> {
        let mut api = ApiConfig::default();
        for (key, value) in self.entries(mapping(value, "api")?, "api") {
            let path = format!("api.{key}");
            match key {
                "listen" => api.listen = scalar(value, &path)?.unwrap_or(api.listen),
                "username" => api.username = optional(value, &path)?,
                "password" => api.password = optional(value, &path)?,
                "token" => api.token = optional(value, &path)?,
                "max_connections" => api.max_connections = count(value, &path)?,
                "max_connections_per_ip" => api.max_connections_per_ip = count(value, &path)?,
                "y4m_max_pixels" => api.y4m_max_pixels = ranged(value, &path, 64, 268_435_456)?,
                "y4m_max_fps" => api.y4m_max_fps = ranged(value, &path, 1, 240)?.and_then(|n| u32::try_from(n).ok()),
                "origin" => api.origin = super::origins::origin(value, &path)?,
                "frame_ancestors" => api.frame_ancestors = super::origins::frame_ancestors(value, &path)?,
                // HTTPS, a Unix socket, a prefix and the proxies in front (D62).
                "tls_listen" => api.tls.listen = optional(value, &path)?,
                "tls_cert" => api.tls.cert = optional(value, &path)?,
                "tls_key" => api.tls.key = optional(value, &path)?,
                "unix_listen" => api.unix_listen = optional(value, &path)?,
                "base_path" => api.base_path = super::edge::base_path(value, &path)?,
                "trusted_proxies" => api.trusted_proxies = super::edge::trusted_proxies(value, &path)?,
                // The streams' limits (D16).
                "max_streams" => api.streams.max_streams = count(value, &path)?,
                "max_consumers_per_stream" => api.streams.max_consumers_per_stream = count(value, &path)?,
                "max_frame_mib" => api.streams.max_frame_mib = bounded(value, &path, MAX_MIB)?,
                "gop_cache_mib" => api.streams.gop_cache_mib = bounded(value, &path, MAX_MIB)?,
                "max_dynamic_streams" => api.streams.max_dynamic_streams = dynamic_streams(value, &path)?,
                "output_memory" => api.output_memory = super::output_memory::parse(value, &path)?,
                "idle_grace_ms" => api.streams.idle_grace_ms = grace(value, &path)?,
                "transcode_idle_grace_ms" => api.streams.transcode_idle_grace_ms = grace(value, &path)?,
                "allow_unauthenticated" => {
                    api.allow_unauthenticated = match value {
                        Value::Bool(b) => *b,
                        Value::Null => false,
                        _ => return Err(invalid(&path, "true or false")),
                    }
                }
                // go2rtc's opt-in to authenticate loopback callers too, which
                // openIVR writes: oxrtc always does (D7). Turning it off is
                // not followed, and said.
                "local_auth" => match value {
                    Value::Bool(true) | Value::Null => {}
                    Value::Bool(false) => self.warnings.push(
                        "api.local_auth: false is not followed: oxrtc authenticates loopback callers too (D7)".into(),
                    ),
                    _ => return Err(invalid(&path, "true or false")),
                },
                "reported_version" => api.reported_version = super::permissions::reported_version(value, &path)?,
                // The web interface (D50): on unless the file turns it off.
                "web_ui" => {
                    api.web_ui = match value {
                        Value::Bool(b) => *b,
                        Value::Null => true,
                        _ => return Err(invalid(&path, "true or false")),
                    }
                }
                // MediaMTX's control API under /v3 (F21C3): on unless turned off.
                "v3" => {
                    api.v3 = match value {
                        Value::Bool(b) => *b,
                        Value::Null => true,
                        _ => return Err(invalid(&path, "true or false")),
                    }
                }
                // MediaMTX's WebRTC URL layout (F11 WHIPR3): on unless turned off.
                "mediamtx_routes" => {
                    api.mediamtx_routes = match value {
                        Value::Bool(b) => *b,
                        Value::Null => true,
                        _ => return Err(invalid(&path, "true or false")),
                    }
                }
                // The RTSPtoWeb routes (HASSHM1).
                "rtsp_to_web" => {
                    api.rtsp_to_web.enabled = match value {
                        Value::Bool(b) => *b,
                        Value::Null => true,
                        _ => return Err(invalid(&path, "true or false")),
                    }
                }
                "rtsp_to_web_max" => {
                    if let Some(max) = bounded(value, &path, crate::rtsptoweb::MAX_STREAMS_LIMIT)? {
                        api.rtsp_to_web.max_streams = max;
                    }
                }
                "rtsp_to_web_idle_s" => {
                    if let Some(secs) = bounded(value, &path, crate::rtsptoweb::MAX_IDLE_SECS)? {
                        api.rtsp_to_web.idle = std::time::Duration::from_secs(secs as u64);
                    }
                }
                other if super::permissions::key(&mut api.permissions, other, value, &path)? => {}
                other if super::timeouts::api_key(&mut api.timeouts, other, value, &path)? => {}
                other if super::ingest::api_key(&mut api.ingest, other, value, &path)? => {}
                other => self.warn_unknown("api.", other),
            }
        }
        api.tls.warnings("api", &mut self.warnings);
        Ok(api)
    }

    fn rtsp(&mut self, value: &Value) -> Result<RtspSection, ConfigError> {
        let mut rtsp = RtspSection::default();
        let mut transports_given = false;
        for (key, value) in self.entries(mapping(value, "rtsp")?, "rtsp") {
            match key {
                "listen" => rtsp.listen = scalar(value, "rtsp.listen")?.unwrap_or(rtsp.listen),
                "max_connections" => rtsp.max_connections = count(value, "rtsp.max_connections")?,
                "max_connections_per_ip" => {
                    rtsp.max_connections_per_ip = count(value, "rtsp.max_connections_per_ip")?;
                }
                "transports" => {
                    rtsp.transports = super::transports::transports(value, "rtsp.transports")?;
                    transports_given = !matches!(value, Value::Null);
                }
                "udp_listen" => rtsp.udp_listen = optional(value, "rtsp.udp_listen")?,
                "tls_listen" => rtsp.tls.listen = optional(value, "rtsp.tls_listen")?,
                "tls_cert" => rtsp.tls.cert = optional(value, "rtsp.tls_cert")?,
                "tls_key" => rtsp.tls.key = optional(value, "rtsp.tls_key")?,
                "trusted_proxies" => {
                    rtsp.trusted_proxies = super::edge::trusted_proxies(value, "rtsp.trusted_proxies")?
                }
                "username" => rtsp.username = optional(value, "rtsp.username")?,
                "password" => rtsp.password = optional(value, "rtsp.password")?,
                // oxrtc only (D24): go2rtc takes a loopback reader unchecked.
                "local_auth" => {
                    rtsp.local_auth = match value {
                        Value::Bool(b) => *b,
                        Value::Null => true,
                        _ => return Err(invalid("rtsp.local_auth", "true or false")),
                    }
                }
                // oxrtc only (F12D2): ONVIF's back channel, go2rtc's `?backchannel=1`.
                "allow_talk" => {
                    rtsp.allow_talk = match value {
                        Value::Bool(b) => *b,
                        Value::Null => true,
                        _ => return Err(invalid("rtsp.allow_talk", "true or false")),
                    }
                }
                "client" => rtsp.client = self.rtsp_client(value)?,
                other if queue_key(&mut rtsp.queue, other, value, &format!("rtsp.{other}"))? => {}
                other if super::timeouts::rtsp_key(&mut rtsp, other, value, &format!("rtsp.{other}"))? => {}
                other if super::rtsp_publish::key(&mut rtsp.publish, other, value, &format!("rtsp.{other}"))? => {}
                other => self.warn_unknown("rtsp.", other),
            }
        }
        rtsp.tls.warnings("rtsp", &mut self.warnings);
        super::transports::udp_agrees(&mut rtsp, transports_given)?;
        rtsp_credential(&rtsp)?;
        super::rtsp_publish::agrees(&rtsp)?;
        Ok(rtsp)
    }

    /// `rtsp.client:`, a map of its own (F13C1).
    fn rtsp_client(&mut self, value: &Value) -> Result<super::RtspClientSection, ConfigError> {
        let mut client = super::RtspClientSection::default();
        for (key, value) in self.entries(mapping(value, "rtsp.client")?, "rtsp.client") {
            if !super::rtsp_client::key(&mut client, key, value, &format!("rtsp.client.{key}"))? {
                self.warn_unknown("rtsp.client.", key);
            }
        }
        Ok(client)
    }

    fn webrtc(&mut self, value: &Value) -> Result<WebRtcSection, ConfigError> {
        let mut webrtc = WebRtcSection::default();
        for (key, value) in self.entries(mapping(value, "webrtc")?, "webrtc") {
            match key {
                "listen" => webrtc.listen = scalar(value, "webrtc.listen")?.unwrap_or(webrtc.listen),
                "candidates" => {
                    let list = string_list(value, "webrtc.candidates")?;
                    super::filters::check_candidates(&list)?;
                    webrtc.candidates = list;
                }
                "ice_servers" => webrtc.ice_servers = self.ice_servers(value)?,
                "filters" => webrtc.filters = super::filters::parse(value, &mut self.warnings)?,
                "max_sessions" => webrtc.max_sessions = count(value, "webrtc.max_sessions")?,
                "max_sessions_per_ip" => {
                    webrtc.max_sessions_per_ip = count(value, "webrtc.max_sessions_per_ip")?;
                }
                "max_pull_sessions" => webrtc.max_pull_sessions = count(value, "webrtc.max_pull_sessions")?,
                "pull_stun_timeout_ms" => {
                    webrtc.pull_stun_timeout_ms = pull_timeout(value, "webrtc.pull_stun_timeout_ms")?;
                }
                "pull_handshake_timeout_ms" => {
                    webrtc.pull_handshake_timeout_ms = pull_timeout(value, "webrtc.pull_handshake_timeout_ms")?;
                }
                "pull_tcp_after_ms" => {
                    webrtc.pull_tcp_after_ms = pull_timeout(value, "webrtc.pull_tcp_after_ms")?;
                }
                "pull_tracks_timeout_ms" => {
                    webrtc.pull_tracks_timeout_ms = pull_timeout(value, "webrtc.pull_tracks_timeout_ms")?;
                }
                "pull_interfaces" => super::filters::set_pull(&mut webrtc.pull_filters, "interfaces", value)?,
                "pull_ips" => super::filters::set_pull(&mut webrtc.pull_filters, "ips", value)?,
                "pull_networks" => super::filters::set_pull(&mut webrtc.pull_filters, "networks", value)?,
                "pull_loopback" => super::filters::set_pull(&mut webrtc.pull_filters, "loopback", value)?,
                "pull_udp_ports" => super::filters::set_pull(&mut webrtc.pull_filters, "udp_ports", value)?,
                "max_publishers" => webrtc.max_publishers = count(value, "webrtc.max_publishers")?,
                "max_publishers_per_ip" => {
                    webrtc.max_publishers_per_ip = count(value, "webrtc.max_publishers_per_ip")?;
                }
                "publish_max_mbps" => webrtc.publish_max_mbps = publish_mbps(value)?,
                "track_gather_timeout_ms" => {
                    webrtc.track_gather_timeout_ms = pull_timeout(value, "webrtc.track_gather_timeout_ms")?;
                }
                "handshake_timeout_ms" => {
                    webrtc.handshake_timeout_ms = pull_timeout(value, "webrtc.handshake_timeout_ms")?;
                }
                "lip_sync" => {
                    webrtc.lip_sync = match value {
                        Value::Bool(b) => *b,
                        Value::Null => true,
                        _ => return Err(invalid("webrtc.lip_sync", "true or false")),
                    }
                }
                "max_sound_late_ms" => webrtc.max_sound_late_ms = sound_late(value)?,
                "sound_lag_ms" => webrtc.sound_lag_ms = sound_lag(value)?,
                "stall_hold_ms" => webrtc.stall_hold_ms = stall_hold(value)?,
                "allow_microphone" => {
                    webrtc.allow_microphone = match value {
                        Value::Bool(b) => *b,
                        Value::Null => true,
                        _ => return Err(invalid("webrtc.allow_microphone", "true or false")),
                    }
                }
                other if queue_key(&mut webrtc.queue, other, value, &format!("webrtc.{other}"))? => {}
                other => self.warn_unknown("webrtc.", other),
            }
        }
        Ok(webrtc)
    }

    fn ice_servers(&mut self, value: &Value) -> Result<Vec<IceServer>, ConfigError> {
        let items = match value {
            Value::Null => return Ok(Vec::new()),
            Value::Sequence(items) => items,
            _ => return Err(invalid("webrtc.ice_servers", "a list")),
        };
        let mut servers = Vec::with_capacity(items.len());
        for (i, item) in items.iter().enumerate() {
            let path = format!("webrtc.ice_servers[{i}]");
            let mut server = IceServer::default();
            for (key, value) in self.entries(mapping(item, &path)?, &path) {
                let field = format!("{path}.{key}");
                match key {
                    "urls" => server.urls = string_list(value, &field)?,
                    "username" => server.username = optional(value, &field)?,
                    "credential" => server.credential = optional(value, &field)?,
                    other => self.warn_unknown(&format!("{path}."), other),
                }
            }
            servers.push(server);
        }
        Ok(servers)
    }

    fn streams(&mut self, value: &Value) -> Result<Vec<(String, Vec<String>)>, ConfigError> {
        let mut streams = Vec::new();
        for (name, value) in self.entries(mapping(value, "streams")?, "streams") {
            let mut sources = string_list(value, &format!("streams.{}", shown(name)))?;
            // go2rtc's `streams: camera1:`, a stream with no source that a
            // client publishes into (FFmpeg's `-f rtsp`), MediaMTX's
            // `source: publisher`: it has the one source nothing runs.
            if sources.is_empty() {
                sources.push(oxrtc_core::publisher::PUBLISHER_SPEC.to_owned());
            }
            streams.push((name.to_owned(), sources));
        }
        Ok(streams)
    }

    fn publish(&mut self, value: &Value) -> Result<super::PublishSection, ConfigError> {
        let mut publish = super::PublishSection::default();
        for (key, value) in self.entries(mapping(value, "publish")?, "publish") {
            super::publish::key(&mut publish, key, value, &format!("publish.{}", shown(key)))?;
        }
        Ok(publish)
    }

    fn ffmpeg(&mut self, value: &Value) -> Result<FfmpegSection, ConfigError> {
        let mut ffmpeg = FfmpegSection::default();
        for (key, value) in self.entries(mapping(value, "ffmpeg")?, "ffmpeg") {
            let path = format!("ffmpeg.{}", shown(key));
            match key {
                "bin" => ffmpeg.bin = optional(value, &path)?.map(PathBuf::from),
                "max_processes" => ffmpeg.max_processes = count(value, &path)?,
                "max_memory_mib" => ffmpeg.max_memory_mib = count(value, &path)?,
                "native_audio" => {
                    ffmpeg.native_audio = match value {
                        Value::Bool(b) => Some(*b),
                        Value::Null => None,
                        _ => return Err(invalid("ffmpeg.native_audio", "true or false")),
                    }
                }
                "video_fallback" => {
                    ffmpeg.video_fallback = match value {
                        Value::Bool(b) => Some(*b),
                        Value::Null => None,
                        _ => return Err(invalid("ffmpeg.video_fallback", "true or false")),
                    }
                }
                "h265_to_h264" => {
                    ffmpeg.h265_to_h264 = match value {
                        Value::Bool(b) => Some(*b),
                        Value::Null => None,
                        _ => return Err(invalid("ffmpeg.h265_to_h264", "true or false")),
                    }
                }
                "allow_files" => {
                    ffmpeg.allow_files = string_list(value, &path)?
                        .into_iter()
                        .map(|root| {
                            let root = PathBuf::from(root);
                            // Rooted, not `is_absolute`: `/media` on Windows has no drive and is still a root.
                            if root.has_root() { Ok(root) } else { Err(invalid(&path, "absolute paths")) }
                        })
                        .collect::<Result<_, _>>()?;
                }
                "allow_devices" => {
                    ffmpeg.allow_devices = match value {
                        Value::Bool(b) => Some(*b),
                        Value::Null => None,
                        _ => return Err(invalid("ffmpeg.allow_devices", "true or false")),
                    }
                }
                "allow_screen" => {
                    ffmpeg.allow_screen = match value {
                        Value::Bool(b) => Some(*b),
                        Value::Null => None,
                        _ => return Err(invalid("ffmpeg.allow_screen", "true or false")),
                    }
                }
                "allow_listen" => {
                    ffmpeg.allow_listen = match value {
                        Value::Bool(b) => Some(*b),
                        Value::Null => None,
                        _ => return Err(invalid("ffmpeg.allow_listen", "true or false")),
                    }
                }
                template => {
                    let text = scalar(value, &path)?.unwrap_or_default();
                    ffmpeg.templates.insert(template.to_owned(), text);
                }
            }
        }
        Ok(ffmpeg)
    }

    fn hls(&mut self, value: &Value) -> Result<HlsSection, ConfigError> {
        let mut hls = HlsSection::default();
        for (key, value) in self.entries(mapping(value, "hls")?, "hls") {
            if !super::hls::key(&mut hls, key, value, &format!("hls.{key}"))? {
                self.warn_unknown("hls.", key);
            }
        }
        hls.check()?;
        Ok(hls)
    }

    fn rtmp(&mut self, value: &Value) -> Result<super::RtmpSection, ConfigError> {
        let mut rtmp = super::RtmpSection::default();
        // `rtmp: false` is how a MediaMTX file says it wants no RTMP.
        if *value == Value::Bool(false) {
            return Ok(rtmp);
        }
        for (key, value) in self.entries(mapping(value, "rtmp")?, "rtmp") {
            if !super::rtmp::key(&mut rtmp, key, value, &format!("rtmp.{key}"))? {
                self.warn_unknown("rtmp.", key);
            }
        }
        Ok(rtmp)
    }

    fn onvif(&mut self, value: &Value) -> Result<super::OnvifSection, ConfigError> {
        let mut onvif = super::OnvifSection::default();
        for (key, value) in self.entries(mapping(value, "onvif")?, "onvif") {
            if !super::onvif::key(&mut onvif, key, value, &format!("onvif.{key}"))? {
                self.warn_unknown("onvif.", key);
            }
        }
        onvif.check()?;
        Ok(onvif)
    }

    fn talk(&mut self, value: &Value) -> Result<super::TalkSection, ConfigError> {
        let mut talk = super::TalkSection::default();
        for (key, value) in self.entries(mapping(value, "talk")?, "talk") {
            match key {
                "tts" => talk.tts = self.talk_tts(value)?,
                _ => {
                    if !super::talk::key(&mut talk, key, value, &format!("talk.{key}"))? {
                        self.warn_unknown("talk.", key);
                    }
                }
            }
        }
        Ok(talk)
    }

    /// `talk.tts:`, a map of its own (F12C3).
    fn talk_tts(&mut self, value: &Value) -> Result<super::TtsSection, ConfigError> {
        let mut tts = super::TtsSection::default();
        for (key, value) in self.entries(mapping(value, "talk.tts")?, "talk.tts") {
            if !super::talk_tts::key(&mut tts, key, value, &format!("talk.tts.{key}"))? {
                self.warn_unknown("talk.tts.", key);
            }
        }
        Ok(tts)
    }

    fn hass(&mut self, value: &Value) -> Result<super::HassSection, ConfigError> {
        let mut hass = super::HassSection::default();
        for (key, value) in self.entries(mapping(value, "hass")?, "hass") {
            if !super::hass::key(&mut hass, key, value, &format!("hass.{key}"))? {
                self.warn_unknown("hass.", key);
            }
        }
        Ok(hass)
    }

    fn sources(&mut self, value: &Value) -> Result<super::SourcesSection, ConfigError> {
        let mut sources = super::SourcesSection::default();
        for (key, value) in self.entries(mapping(value, "sources")?, "sources") {
            if !super::sources::key(&mut sources, key, value, &format!("sources.{key}"))? {
                self.warn_unknown("sources.", key);
            }
        }
        Ok(sources)
    }

    fn playback(&mut self, value: &Value) -> Result<super::PlaybackSection, ConfigError> {
        let mut playback = super::PlaybackSection::default();
        for (key, value) in self.entries(mapping(value, "playback")?, "playback") {
            if !super::playback::key(&mut playback, key, value, &format!("playback.{key}"))? {
                self.warn_unknown("playback.", key);
            }
        }
        playback.tls.warnings("playback", &mut self.warnings);
        Ok(playback)
    }

    fn app(&mut self, value: &Value) -> Result<super::AppSection, ConfigError> {
        let mut app = super::AppSection::default();
        for (key, value) in self.entries(mapping(value, "app")?, "app") {
            if !super::app::key(&mut app, key, value, &format!("app.{key}"))? {
                self.warn_unknown("app.", key);
            }
        }
        Ok(app)
    }

    fn vendors(&mut self, value: &Value) -> Result<super::VendorsSection, ConfigError> {
        let mut vendors = super::VendorsSection::default();
        for (name, value) in self.entries(mapping(value, "vendors")?, "vendors") {
            let mut vendor = super::vendors::VendorConfig::default();
            for (key, value) in self.entries(mapping(value, &format!("vendors.{name}"))?, &format!("vendors.{name}")) {
                if !super::vendors::key(&mut vendor, key, value, &format!("vendors.{name}.{key}"))? {
                    self.warn_unknown(&format!("vendors.{name}."), key);
                }
            }
            vendors.insert(name.to_owned(), vendor);
        }
        Ok(vendors)
    }

    fn profiling(&mut self, value: &Value) -> Result<super::ProfilingSection, ConfigError> {
        let mut profiling = super::ProfilingSection::default();
        for (key, value) in self.entries(mapping(value, "profiling")?, "profiling") {
            if !super::profiling::key(&mut profiling, key, value, &format!("profiling.{key}"))? {
                self.warn_unknown("profiling.", key);
            }
        }
        Ok(profiling)
    }

    fn metrics(&mut self, value: &Value) -> Result<super::MetricsSection, ConfigError> {
        let mut metrics = super::MetricsSection::default();
        for (key, value) in self.entries(mapping(value, "metrics")?, "metrics") {
            if !super::metrics::key(&mut metrics, key, value, &format!("metrics.{key}"))? {
                self.warn_unknown("metrics.", key);
            }
        }
        Ok(metrics)
    }

    fn log(&mut self, value: &Value) -> Result<LogSection, ConfigError> {
        let mut log = LogSection::default();
        for (key, value) in self.entries(mapping(value, "log")?, "log") {
            if !super::log_section::key(&mut log, key, value, &format!("log.{key}"))? {
                self.warn_unknown("log.", key);
            }
        }
        Ok(log)
    }
}

pub(super) fn parse(text: &str) -> Result<(Config, Vec<String>), ConfigError> {
    let root: Value = if text.trim().is_empty() {
        Value::Null
    } else {
        serde_norway::from_str(text).map_err(|e| ConfigError::Yaml(e.to_string()))?
    };
    let mut walker = Walker { warnings: Vec::new() };
    let mut config = Config::default();
    for (key, value) in walker.entries(mapping(&root, "the document")?, "the document") {
        match key {
            "api" => config.api = walker.api(value)?,
            "rtsp" => config.rtsp = walker.rtsp(value)?,
            "webrtc" => config.webrtc = walker.webrtc(value)?,
            "rtmp" => config.rtmp = walker.rtmp(value)?,
            "streams" => config.streams = walker.streams(value)?,
            "preload" => config.preload = super::preload::parse(value)?,
            "publish" => config.publish = walker.publish(value)?,
            "ffmpeg" => config.ffmpeg = walker.ffmpeg(value)?,
            "hls" => config.hls = walker.hls(value)?,
            "record" => config.record = super::record::parse(value, &mut walker.warnings)?,
            "talk" => config.talk = walker.talk(value)?,
            "onvif" => config.onvif = walker.onvif(value)?,
            "always_available" => config.always_available = super::always::parse(value, &mut walker.warnings)?,
            "hass" => config.hass = walker.hass(value)?,
            "hooks" => config.hooks = super::hooks::parse(value, &mut walker.warnings)?,
            "sources" => config.sources = walker.sources(value)?,
            "playback" => config.playback = walker.playback(value)?,
            "vendors" => config.vendors = walker.vendors(value)?,
            "log" => config.log = walker.log(value)?,
            "profiling" => config.profiling = walker.profiling(value)?,
            "metrics" => config.metrics = walker.metrics(value)?,
            "app" => config.app = walker.app(value)?,
            "paths" => config.paths.entries = super::paths::entries(value, &mut walker.warnings)?,
            "pathDefaults" => {
                config.paths.defaults = super::paths::partial(value, "pathDefaults", &mut walker.warnings)?
            }
            // The names for `${NAME}` (expand.rs reads them from the raw text,
            // before the file is parsed): here the shape is all that is held.
            "env" => {
                mapping(value, "env")?;
            }
            other if super::vendors::VENDOR_SECTIONS.contains(&other) => {}
            other => walker.warn_unknown("", other),
        }
    }
    super::timeouts::check(&config.api, &config.hls)?;
    super::paths_rules::check(&config.paths)?;
    Ok((config, walker.warnings))
}
