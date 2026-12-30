//! `sources:` (oxrtc only): what the sources that listen for a sender
//! (`udp://`, `rtp://`, MPEG-TS pushed at a port) share, each left out at the
//! default of `oxrtc_net`.
//!
//! go2rtc 1.9.15 has no such section (it listens for nothing but its own
//! servers) and reads a file that carries one unchanged. MediaMTX 1.21.3 has
//! `udpReadBufferSize` (default: the operating system's) and no bound on how
//! many listening sources a path list may hold.

use oxrtc_net::{
    DEFAULT_MAX_LISTENERS, DEFAULT_UDP_READ_BUFFER_KIB, ListenerRegistry, MAX_LISTENERS, MAX_UDP_READ_BUFFER_KIB,
};
use serde_norway::Value;

use super::ConfigError;
use super::yaml::bounded;

/// `sources:`; `None` is the default of the key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SourcesSection {
    /// `sources.udp_read_buffer_kib`: the receive buffer asked for each UDP
    /// listener, in KiB; 0 leaves the operating system's (MediaMTX's default).
    pub udp_read_buffer_kib: Option<usize>,
    /// `sources.max_listeners`: listening sockets held at once, every
    /// listening source together.
    pub max_listeners: Option<usize>,
    /// `sources.hls_allow_private_targets`: an HLS playlist may name targets
    /// in a more private network than its own.
    pub hls_allow_private_targets: Option<bool>,
}

impl SourcesSection {
    /// The receive buffer to ask for, in KiB (0: the system's).
    pub fn udp_read_buffer_kib(&self) -> usize {
        self.udp_read_buffer_kib.unwrap_or(DEFAULT_UDP_READ_BUFFER_KIB)
    }

    /// How many listening sockets may be held at once.
    pub fn max_listeners(&self) -> usize {
        self.max_listeners.unwrap_or(DEFAULT_MAX_LISTENERS)
    }

    /// Whether an HLS playlist may name a target in a more private network
    /// than its own (`false` by default: D238).
    pub fn hls_allow_private_targets(&self) -> bool {
        self.hls_allow_private_targets.unwrap_or(false)
    }

    /// The registry the listening sources take their slots from.
    pub fn registry(&self) -> ListenerRegistry {
        ListenerRegistry::new(self.max_listeners())
    }
}

/// Every key of `sources:`, in the order the documents list them.
pub const SOURCES_KEYS: [&str; 3] = ["udp_read_buffer_kib", "max_listeners", "hls_allow_private_targets"];

/// Reads `sources.<key>` into `sources`; whether it is one of its keys.
pub(super) fn key(sources: &mut SourcesSection, key: &str, value: &Value, path: &str) -> Result<bool, ConfigError> {
    match key {
        "udp_read_buffer_kib" => sources.udp_read_buffer_kib = buffer(value, path)?,
        "max_listeners" => sources.max_listeners = bounded(value, path, MAX_LISTENERS)?,
        "hls_allow_private_targets" => sources.hls_allow_private_targets = super::always_keys::flag(value, path)?,
        _ => return Ok(false),
    }
    Ok(true)
}

/// A buffer size in KiB from 0 (the system's) to [`MAX_UDP_READ_BUFFER_KIB`],
/// or `None` for an empty value (the default).
fn buffer(value: &Value, path: &str) -> Result<Option<usize>, ConfigError> {
    let expected =
        || ConfigError::Invalid(format!("{path}: expected a whole number from 0 to {MAX_UDP_READ_BUFFER_KIB}"));
    match value {
        Value::Null => Ok(None),
        Value::Number(n) => n
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .filter(|n| *n <= MAX_UDP_READ_BUFFER_KIB)
            .map(Some)
            .ok_or_else(expected),
        _ => Err(expected()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::parse;

    #[test]
    fn an_empty_section_is_the_defaults() {
        let section = SourcesSection::default();
        assert_eq!(section.udp_read_buffer_kib(), DEFAULT_UDP_READ_BUFFER_KIB);
        assert_eq!(section.max_listeners(), DEFAULT_MAX_LISTENERS);
        assert!(!section.hls_allow_private_targets());
        assert_eq!(section.registry().max(), DEFAULT_MAX_LISTENERS);
    }

    #[test]
    fn each_key_is_read_and_reaches_its_bound() {
        let (config, said) = parse("sources:\n  udp_read_buffer_kib: 16384\n  max_listeners: 3\n").unwrap();
        assert!(said.is_empty(), "{said:?}");
        assert_eq!(config.sources.udp_read_buffer_kib(), 16_384);
        assert_eq!(config.sources.registry().max(), 3);
        let (config, _) = parse("sources:\n  hls_allow_private_targets: true\n").unwrap();
        assert!(config.sources.hls_allow_private_targets());
        let (config, _) = parse("sources:\n  udp_read_buffer_kib: 0\n").unwrap();
        assert_eq!(config.sources.udp_read_buffer_kib(), 0);
    }

    #[test]
    fn a_value_out_of_range_is_refused_by_its_path() {
        for (yaml, key) in [
            ("sources:\n  udp_read_buffer_kib: 262145\n", "sources.udp_read_buffer_kib"),
            ("sources:\n  udp_read_buffer_kib: -1\n", "sources.udp_read_buffer_kib"),
            ("sources:\n  udp_read_buffer_kib: big\n", "sources.udp_read_buffer_kib"),
            ("sources:\n  max_listeners: 0\n", "sources.max_listeners"),
            ("sources:\n  max_listeners: 1025\n", "sources.max_listeners"),
        ] {
            let error = parse(yaml).unwrap_err().to_string();
            assert!(error.contains(key), "{error}");
        }
    }

    #[test]
    fn an_unknown_key_is_warned_about() {
        let (_, said) = parse("sources:\n  nope: 1\n").unwrap();
        assert_eq!(said, ["unknown key sources.nope ignored"]);
    }
}
