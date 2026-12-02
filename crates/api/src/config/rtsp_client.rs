//! `rtsp.client:` (oxrtc only, F13C1): what an RTSP source, a camera this
//! server reads, does when its URL says nothing. The same names as the
//! source's fragments (`#transport=`), so a file and a URL read alike.
//!
//! go2rtc 1.9.15 has no such section (its `transport` is a fragment of each
//! source and TCP when absent); MediaMTX 1.21.3's `rtspTransport` is a key of
//! each path, `automatic` by default. A file that carries neither loads
//! unchanged and reads over TCP, as go2rtc does and as the owner's cameras
//! need.

use serde_norway::Value;

use super::ConfigError;

/// The values of `rtsp.client.transport`: the RTSP client's own list
/// (`oxrtc_rtsp_client::ClientTransport::CHOICES`, held to this one by a test
/// of the binary).
pub const RTSP_CLIENT_TRANSPORTS: [&str; 4] = ["tcp", "udp", "multicast", "auto"];

/// `rtsp.client:`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RtspClientSection {
    /// `rtsp.client.transport`: how a source with no `#transport=` is read,
    /// one of [`RTSP_CLIENT_TRANSPORTS`] (MediaMTX's `automatic` is accepted
    /// and kept as `auto`).
    pub transport: String,
}

impl Default for RtspClientSection {
    fn default() -> Self {
        Self { transport: RTSP_CLIENT_TRANSPORTS[0].to_owned() }
    }
}

/// Reads `rtsp.client.<key>`; whether it is one of its keys.
pub(super) fn key(section: &mut RtspClientSection, key: &str, value: &Value, path: &str) -> Result<bool, ConfigError> {
    match key {
        "transport" => {
            let text = match value {
                Value::Null => return Ok(true),
                Value::String(text) => text.trim().to_ascii_lowercase(),
                _ => return Err(expected(path)),
            };
            let name = if text == "automatic" { "auto".to_owned() } else { text };
            if !RTSP_CLIENT_TRANSPORTS.contains(&name.as_str()) {
                return Err(expected(path));
            }
            section.transport = name;
        }
        _ => return Ok(false),
    }
    Ok(true)
}

fn expected(path: &str) -> ConfigError {
    ConfigError::Invalid(format!("{path}: expected one of {}", RTSP_CLIENT_TRANSPORTS.join(", ")))
}

#[cfg(test)]
mod tests {
    use crate::config::parse;

    #[test]
    fn the_default_is_tcp_and_a_file_without_the_section_changes_nothing() {
        let (config, said) = parse("rtsp:\n  listen: \"127.0.0.1:8554\"\n").unwrap();
        assert_eq!(config.rtsp.client.transport, "tcp");
        assert!(said.is_empty(), "{said:?}");
    }

    #[test]
    fn each_transport_is_read_and_automatic_is_auto() {
        for (given, kept) in [
            ("tcp", "tcp"),
            ("udp", "udp"),
            ("multicast", "multicast"),
            ("auto", "auto"),
            ("automatic", "auto"),
            ("UDP", "udp"),
        ] {
            let (config, said) = parse(&format!("rtsp:\n  client:\n    transport: {given}\n")).unwrap();
            assert_eq!(config.rtsp.client.transport, kept, "{given}");
            assert!(said.is_empty(), "{said:?}");
        }
        let (config, _) = parse("rtsp:\n  client:\n    transport:\n").unwrap();
        assert_eq!(config.rtsp.client.transport, "tcp", "empty is the default");
    }

    #[test]
    fn a_bad_transport_names_the_key_and_the_choices_and_never_the_value() {
        for bad in ["sctp", "'tcp,udp'", "1", "[tcp]", "{a: b}", "true"] {
            let error = parse(&format!("rtsp:\n  client:\n    transport: {bad}\n")).unwrap_err().to_string();
            assert!(error.contains("rtsp.client.transport") && error.contains("tcp, udp, multicast, auto"), "{error}");
            assert!(!error.contains("sctp"), "{error}");
        }
        assert!(parse("rtsp:\n  client: 5\n").is_err(), "a map");
    }

    #[test]
    fn an_unknown_key_is_warned_about() {
        let (_, said) = parse("rtsp:\n  client:\n    speed: 1\n").unwrap();
        assert_eq!(said, ["unknown key rtsp.client.speed ignored"]);
    }
}
