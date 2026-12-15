//! `rtsp.client:` (oxrtc only, F13C1, F13C2): what an RTSP source, a camera this
//! server reads, does when its URL says nothing. The same names as the
//! source's fragments (`#transport=`), so a file and a URL read alike.
//!
//! go2rtc 1.9.15 has no such section (its `transport` is a fragment of each
//! source and TCP when absent); MediaMTX 1.21.3's `rtspTransport` is a key of
//! each path, `automatic` by default. A file that carries neither loads
//! unchanged and reads over TCP, as go2rtc does and as the owner's cameras
//! need.

use std::net::IpAddr;

use serde_norway::Value;

use super::ConfigError;

/// The values of `rtsp.client.transport`: the RTSP client's own list
/// (`oxrtc_rtsp_client::ClientTransport::CHOICES`, held to this one by a test
/// of the binary).
pub const RTSP_CLIENT_TRANSPORTS: [&str; 4] = ["tcp", "udp", "multicast", "auto"];

/// `rtsp.client.udp_ports` by default: MediaMTX's `rtspUDPSourcePortRange`.
pub const DEFAULT_UDP_PORTS: (u16, u16) = (32768, 60999);
/// `rtsp.client.udp_read_buffer_kib` by default: room for a 4K keyframe burst
/// (MediaMTX's `udpReadBufferSize` leaves the OS's size, which loses it).
pub const DEFAULT_UDP_READ_BUFFER_KIB: u32 = 4096;
/// `rtsp.client.udp_reorder_ms` by default: see `docs/DECISIONS.md` (D-F13C2).
pub const DEFAULT_UDP_REORDER_MS: u32 = 50;
/// `rtsp.client.udp_silence_ms` by default: MediaMTX's `automatic` waits 3 s
/// for a first UDP packet (measured, D144).
pub const DEFAULT_UDP_SILENCE_MS: u32 = 3000;
/// `rtsp.client.udp_grace_ms` by default: see `docs/DECISIONS.md` (D144).
pub const DEFAULT_UDP_GRACE_MS: u32 = 750;
/// The most `udp_silence_ms` and `udp_grace_ms` take.
pub const MAX_UDP_SILENCE_MS: u32 = 60_000;
/// The most `udp_read_buffer_kib` takes: 64 MiB.
pub const MAX_UDP_READ_BUFFER_KIB: u32 = 65_536;
/// The most `udp_reorder_ms` takes: a gap is never waited for longer.
pub const MAX_UDP_REORDER_MS: u32 = 5000;

/// `rtsp.client:`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RtspClientSection {
    /// `rtsp.client.udp_ports`: the local ports (an even one for RTP and the
    /// next for RTCP) a UDP source binds, both ends included.
    pub udp_ports: (u16, u16),
    /// `rtsp.client.udp_read_buffer_kib`: the receive buffer asked of the OS
    /// for each UDP socket; 0 leaves the OS's.
    pub udp_read_buffer_kib: u32,
    /// `rtsp.client.udp_reorder_ms`: how long a gap in a UDP stream is
    /// waited for; 0 delivers packets as they come.
    pub udp_reorder_ms: u32,
    /// `rtsp.client.udp_silence_ms`: how long an `auto` source lets UDP send
    /// nothing after PLAY before it reads over TCP; 0 never switches for
    /// silence (a 461 still does).
    pub udp_silence_ms: u32,
    /// `rtsp.client.udp_grace_ms`: after how long without a UDP packet an
    /// `auto` source also opens a TCP session, keeping the first to deliver;
    /// 0 never does (it waits the silence out).
    pub udp_grace_ms: u32,
    /// `rtsp.client.bind`: the local address the RTSP connections and the UDP
    /// sockets of a source are bound to, when the host has several.
    pub bind: Option<IpAddr>,
    /// `rtsp.client.transport`: how a source with no `#transport=` is read,
    /// one of [`RTSP_CLIENT_TRANSPORTS`] (MediaMTX's `automatic` is accepted
    /// and kept as `auto`).
    pub transport: String,
}

impl Default for RtspClientSection {
    fn default() -> Self {
        Self {
            udp_ports: DEFAULT_UDP_PORTS,
            udp_read_buffer_kib: DEFAULT_UDP_READ_BUFFER_KIB,
            udp_reorder_ms: DEFAULT_UDP_REORDER_MS,
            udp_silence_ms: DEFAULT_UDP_SILENCE_MS,
            udp_grace_ms: DEFAULT_UDP_GRACE_MS,
            bind: None,
            transport: RTSP_CLIENT_TRANSPORTS[0].to_owned(),
        }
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
        "udp_ports" => match value {
            Value::Null => {}
            _ => section.udp_ports = ports(value, path)?,
        },
        "udp_read_buffer_kib" => match value {
            Value::Null => {}
            _ => section.udp_read_buffer_kib = whole(value, path, MAX_UDP_READ_BUFFER_KIB)?,
        },
        "udp_reorder_ms" => match value {
            Value::Null => {}
            _ => section.udp_reorder_ms = whole(value, path, MAX_UDP_REORDER_MS)?,
        },
        "udp_silence_ms" => match value {
            Value::Null => {}
            _ => section.udp_silence_ms = whole(value, path, MAX_UDP_SILENCE_MS)?,
        },
        "udp_grace_ms" => match value {
            Value::Null => {}
            _ => section.udp_grace_ms = whole(value, path, MAX_UDP_SILENCE_MS)?,
        },
        "bind" => match value {
            Value::Null => section.bind = None,
            Value::String(text) => {
                let address = text.trim().parse::<IpAddr>().map_err(|_| {
                    ConfigError::Invalid(format!("{path}: expected an IP address of this host, such as 192.168.1.10"))
                })?;
                section.bind = Some(address);
            }
            _ => return Err(ConfigError::Invalid(format!("{path}: expected an IP address of this host"))),
        },
        _ => return Ok(false),
    }
    Ok(true)
}

/// A whole number from 0 to `max`.
fn whole(value: &Value, path: &str, max: u32) -> Result<u32, ConfigError> {
    value
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .filter(|n| *n <= max)
        .ok_or_else(|| ConfigError::Invalid(format!("{path}: expected a whole number from 0 to {max}")))
}

/// `udp_ports`: `[low, high]` or `"low-high"` (MediaMTX writes a list), from
/// 1024 up (the privileged ports are never ours) and room for one pair.
fn ports(value: &Value, path: &str) -> Result<(u16, u16), ConfigError> {
    let bad = || ConfigError::Invalid(format!("{path}: expected two ports from 1024 to 65535, such as [32768, 60999]"));
    let number = |v: &Value| v.as_u64().and_then(|n| u16::try_from(n).ok());
    let (low, high) = match value {
        Value::Sequence(items) => match items.as_slice() {
            [low, high] => (number(low), number(high)),
            _ => return Err(bad()),
        },
        Value::String(text) => {
            let (low, high) = text.split_once('-').ok_or_else(bad)?;
            (low.trim().parse().ok(), high.trim().parse().ok())
        }
        _ => return Err(bad()),
    };
    match (low, high) {
        (Some(low), Some(high)) if low >= 1024 && high > low => Ok((low, high)),
        _ => Err(bad()),
    }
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
    fn the_udp_keys_have_their_defaults_and_are_read() {
        let (config, said) = parse("rtsp:\n  listen: \"127.0.0.1:8554\"\n").unwrap();
        let client = &config.rtsp.client;
        assert_eq!((client.udp_ports, client.udp_read_buffer_kib, client.udp_reorder_ms), ((32768, 60999), 4096, 50));
        assert_eq!((client.udp_silence_ms, client.udp_grace_ms), (3000, 750));
        assert_eq!(client.bind, None);
        assert!(said.is_empty(), "{said:?}");
        let (config, said) = parse(
            "rtsp:\n  client:\n    udp_ports: [40000, 40099]\n    udp_read_buffer_kib: 0\n    udp_reorder_ms: 120\n    udp_silence_ms: 0\n    udp_grace_ms: 200\n    bind: 127.0.0.1\n",
        )
        .unwrap();
        let client = &config.rtsp.client;
        assert_eq!((client.udp_silence_ms, client.udp_grace_ms), (0, 200));
        assert_eq!((client.udp_ports, client.udp_read_buffer_kib, client.udp_reorder_ms), ((40000, 40099), 0, 120));
        assert_eq!(client.bind, Some("127.0.0.1".parse().unwrap()));
        assert!(said.is_empty(), "{said:?}");
        let (config, _) = parse("rtsp:\n  client:\n    udp_ports: \"50000-50010\"\n").unwrap();
        assert_eq!(config.rtsp.client.udp_ports, (50000, 50010));
    }

    #[test]
    fn a_bad_udp_value_names_the_key() {
        for (key, bad) in [
            ("udp_ports", "[40000]"),
            ("udp_ports", "[40000, 39999]"),
            ("udp_ports", "[80, 90]"),
            ("udp_ports", "[40000, 70000]"),
            ("udp_ports", "\"40000\""),
            ("udp_ports", "7"),
            ("udp_read_buffer_kib", "-1"),
            ("udp_read_buffer_kib", "65537"),
            ("udp_read_buffer_kib", "big"),
            ("udp_reorder_ms", "5001"),
            ("udp_reorder_ms", "1.5"),
            ("udp_silence_ms", "60001"),
            ("udp_silence_ms", "-1"),
            ("udp_grace_ms", "soon"),
            ("bind", "example.org"),
            ("bind", "1"),
        ] {
            let error = parse(&format!("rtsp:\n  client:\n    {key}: {bad}\n")).unwrap_err().to_string();
            assert!(error.contains(&format!("rtsp.client.{key}")), "{key}: {bad}: {error}");
        }
    }

    #[test]
    fn an_unknown_key_is_warned_about() {
        let (_, said) = parse("rtsp:\n  client:\n    speed: 1\n").unwrap();
        assert_eq!(said, ["unknown key rtsp.client.speed ignored"]);
    }
}
