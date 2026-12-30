//! `rtmp:` (go2rtc's section, extended): the RTMP listener (SRV3, D243).
//!
//! go2rtc 1.9.15 has `rtmp.listen`, empty by default, and nothing else.
//! MediaMTX 1.21.3 has `rtmp: yes` on `:1935` by default. oxrtc listens only
//! when the file gives an address (D28), and says what it holds a peer to.

use serde_norway::Value;

use super::yaml::{bounded, count, invalid, queue_key, scalar};
use super::{ConfigError, QueueLimits};

/// The longest of the three timeouts: an hour.
const MAX_TIMEOUT: usize = 3600;

/// The most `rtmp.max_message_mib` takes: a message's length is 24 bits.
pub const MAX_MESSAGE_MIB: usize = 16;

/// `rtmp:`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RtmpSection {
    /// `rtmp.listen`: empty (the default), there is no listener.
    pub listen: String,
    /// `rtmp.max_connections`.
    pub max_connections: Option<usize>,
    /// `rtmp.max_connections_per_ip`.
    pub max_connections_per_ip: Option<usize>,
    /// `rtmp.handshake_timeout_seconds`.
    pub handshake_timeout_seconds: Option<usize>,
    /// `rtmp.read_timeout_seconds`.
    pub read_timeout_seconds: Option<usize>,
    /// `rtmp.write_timeout_seconds`.
    pub write_timeout_seconds: Option<usize>,
    /// `rtmp.max_message_mib`: the default is `api.max_frame_mib`.
    pub max_message_mib: Option<usize>,
    /// `rtmp.queue_max_mib` and `rtmp.queue_max_seconds`: a player's budget.
    pub queue: QueueLimits,
    /// `rtmp.create_streams` (default `false`).
    pub create_streams: bool,
    /// `rtmp.override_publisher` (default `true`, MediaMTX's).
    pub override_publisher: bool,
}

impl Default for RtmpSection {
    fn default() -> Self {
        Self {
            listen: String::new(),
            max_connections: None,
            max_connections_per_ip: None,
            handshake_timeout_seconds: None,
            read_timeout_seconds: None,
            write_timeout_seconds: None,
            max_message_mib: None,
            queue: QueueLimits::default(),
            create_streams: false,
            override_publisher: true,
        }
    }
}

fn flag(value: &Value, path: &str) -> Result<Option<bool>, ConfigError> {
    match value {
        Value::Null => Ok(None),
        Value::Bool(b) => Ok(Some(*b)),
        _ => Err(invalid(path, "true or false")),
    }
}

pub(super) fn key(section: &mut RtmpSection, key: &str, value: &Value, path: &str) -> Result<bool, ConfigError> {
    let seconds = || bounded(value, path, MAX_TIMEOUT);
    match key {
        "listen" => section.listen = scalar(value, path)?.map(|l| l.trim().to_owned()).unwrap_or_default(),
        "max_connections" => section.max_connections = count(value, path)?,
        "max_connections_per_ip" => section.max_connections_per_ip = count(value, path)?,
        "handshake_timeout_seconds" => section.handshake_timeout_seconds = seconds()?,
        "read_timeout_seconds" => section.read_timeout_seconds = seconds()?,
        "write_timeout_seconds" => section.write_timeout_seconds = seconds()?,
        "max_message_mib" => section.max_message_mib = bounded(value, path, MAX_MESSAGE_MIB)?,
        "queue_max_mib" | "queue_max_seconds" => return queue_key(&mut section.queue, key, value, path),
        "create_streams" => section.create_streams = flag(value, path)?.unwrap_or(false),
        "override_publisher" => section.override_publisher = flag(value, path)?.unwrap_or(true),
        _ => return Ok(false),
    }
    Ok(true)
}

#[cfg(test)]
#[path = "rtmp_tests.rs"]
mod tests;
