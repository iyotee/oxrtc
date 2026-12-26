//! `webrtc.filters` (go2rtc's, internal/webrtc/README.md): which addresses
//! are advertised, and the range of the UDP port.
//!
//! ```yaml
//! webrtc:
//!   filters:
//!     candidates: [192.168.1.123]   # the addresses found that are advertised ([] none)
//!     loopback: true                # 127.0.0.1 (on unless false)
//!     networks: [udp4, tcp4]        # the transports and families advertised
//!     interfaces: [eno1]            # where a wildcard listen looks
//!     ips: [192.168.1.123]          # the addresses a wildcard listen takes
//!     udp_ports: [50000, 50100]     # the range of the UDP port, when listen has none
//! ```
//!
//! Every list holds at most [`MAX_FILTER_ENTRIES`] entries; an address that is
//! none, a network that is none of `udp4`, `udp6`, `tcp4`, `tcp6` and a range that
//! is not two ports with the first no larger than the second are refused,
//! naming the key and never the value.

use std::net::IpAddr;

use serde_norway::Value;

use super::ConfigError;

/// Most entries of one list.
pub const MAX_FILTER_ENTRIES: usize = 32;
/// Longest interface name kept (Linux's is 15; Windows names are longer).
pub const MAX_INTERFACE_NAME: usize = 128;

/// `webrtc.filters`; `None` filters nothing.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WebRtcFilters {
    /// `candidates`.
    pub candidates: Option<Vec<IpAddr>>,
    /// `loopback`.
    pub loopback: Option<bool>,
    /// `networks`, lower case: `udp4`, `udp6`, `tcp4`, `tcp6`.
    pub networks: Option<Vec<String>>,
    /// `interfaces`.
    pub interfaces: Option<Vec<String>>,
    /// `ips`.
    pub ips: Option<Vec<IpAddr>>,
    /// `udp_ports`: first and last.
    pub udp_ports: Option<(u16, u16)>,
}

/// Every key of `webrtc.filters`, in the order the documents list them.
pub const FILTER_KEYS: [&str; 6] = ["candidates", "loopback", "networks", "interfaces", "ips", "udp_ports"];

fn strings(value: &Value, path: &str) -> Result<Option<Vec<String>>, ConfigError> {
    let bad = || ConfigError::Invalid(format!("{path}: expected a list of at most {MAX_FILTER_ENTRIES} strings"));
    let items = match value {
        Value::Null => return Ok(None),
        Value::Sequence(items) if items.len() <= MAX_FILTER_ENTRIES => items,
        Value::String(one) => return Ok(Some(vec![one.clone()])),
        _ => return Err(bad()),
    };
    items.iter().map(|item| item.as_str().map(str::to_owned).ok_or_else(bad)).collect::<Result<Vec<_>, _>>().map(Some)
}

fn addresses(value: &Value, path: &str) -> Result<Option<Vec<IpAddr>>, ConfigError> {
    let Some(list) = strings(value, path)? else { return Ok(None) };
    list.iter()
        .map(|text| {
            text.trim()
                .trim_start_matches('[')
                .trim_end_matches(']')
                .parse::<IpAddr>()
                .map_err(|_| ConfigError::Invalid(format!("{path}: expected IP addresses")))
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}

/// Longest entry of `webrtc.candidates`, in bytes.
pub const MAX_CANDIDATE_BYTES: usize = 255;

/// `webrtc.candidates`: at most [`MAX_FILTER_ENTRIES`] entries of at most
/// [`MAX_CANDIDATE_BYTES`] bytes (an address, a name or go2rtc's `stun:port`:
/// the WebRTC server says which it takes and warns about the rest).
pub(super) fn check_candidates(list: &[String]) -> Result<(), ConfigError> {
    if list.len() > MAX_FILTER_ENTRIES || list.iter().any(|c| c.len() > MAX_CANDIDATE_BYTES) {
        return Err(ConfigError::Invalid(format!(
            "webrtc.candidates: at most {MAX_FILTER_ENTRIES} entries of {MAX_CANDIDATE_BYTES} bytes"
        )));
    }
    Ok(())
}

/// Reads one key of the vocabulary (`candidates`, `loopback`, `networks`,
/// `interfaces`, `ips`, `udp_ports`) into `filters`; `false` when `key` is none
/// of them. `path` names the key in a refusal.
pub(super) fn set(filters: &mut WebRtcFilters, key: &str, value: &Value, path: &str) -> Result<bool, ConfigError> {
    match key {
        "candidates" => filters.candidates = addresses(value, path)?,
        "ips" => filters.ips = addresses(value, path)?,
        "loopback" => {
            filters.loopback = match value {
                Value::Bool(b) => Some(*b),
                Value::Null => None,
                _ => return Err(ConfigError::Invalid(format!("{path}: expected true or false"))),
            }
        }
        "networks" => {
            filters.networks = strings(value, path)?
                .map(|list| {
                    list.iter()
                        .map(|name| {
                            let lower = name.to_ascii_lowercase();
                            matches!(lower.as_str(), "udp4" | "udp6" | "tcp4" | "tcp6").then_some(lower).ok_or_else(
                                || ConfigError::Invalid(format!("{path}: each is udp4, udp6, tcp4 or tcp6")),
                            )
                        })
                        .collect::<Result<Vec<_>, _>>()
                })
                .transpose()?;
        }
        "interfaces" => {
            filters.interfaces = strings(value, path)?;
            if filters
                .interfaces
                .as_ref()
                .is_some_and(|l| l.iter().any(|n| n.is_empty() || n.len() > MAX_INTERFACE_NAME))
            {
                return Err(ConfigError::Invalid(format!("{path}: names of 1 to {MAX_INTERFACE_NAME} bytes")));
            }
        }
        "udp_ports" => {
            let bad = || {
                ConfigError::Invalid(format!(
                    "{path}: expected [first, last] or 'first-last', two ports from 1 to 65535"
                ))
            };
            filters.udp_ports = match value {
                Value::Null => None,
                Value::Sequence(items) => match items.as_slice() {
                    [first, last] => {
                        let port = |v: &Value| v.as_u64().and_then(|p| u16::try_from(p).ok()).filter(|p| *p > 0);
                        match (port(first), port(last)) {
                            (Some(first), Some(last)) if first <= last => Some((first, last)),
                            _ => return Err(bad()),
                        }
                    }
                    _ => return Err(bad()),
                },
                // `"first-last"`, as `rtsp.client.udp_ports` and MediaMTX write a range.
                Value::String(text) => {
                    let port = |s: &str| s.trim().parse::<u16>().ok().filter(|p| *p > 0);
                    match text.split_once('-').map(|(first, last)| (port(first), port(last))) {
                        Some((Some(first), Some(last))) if first <= last => Some((first, last)),
                        _ => return Err(bad()),
                    }
                }
                _ => return Err(bad()),
            };
        }
        _ => return Ok(false),
    }
    Ok(true)
}

/// Reads one of the five `webrtc.pull_*` keys (`pull_interfaces`, `pull_ips`,
/// `pull_networks`, `pull_loopback`, `pull_udp_ports`): `name` is the key
/// without its `pull_` prefix. The vocabulary and the bounds are the server
/// filters' own.
pub(super) fn set_pull(filters: &mut WebRtcFilters, name: &str, value: &Value) -> Result<(), ConfigError> {
    set(filters, name, value, &format!("webrtc.pull_{name}")).map(drop)
}

/// Reads `webrtc.filters`.
pub(super) fn parse(value: &Value, warnings: &mut Vec<String>) -> Result<WebRtcFilters, ConfigError> {
    let map = match value {
        Value::Null => return Ok(WebRtcFilters::default()),
        Value::Mapping(map) => map,
        _ => return Err(ConfigError::Invalid("webrtc.filters: expected a map".into())),
    };
    let mut filters = WebRtcFilters::default();
    for (key, value) in map {
        let Some(key) = key.as_str() else {
            warnings.push("non-string key in webrtc.filters ignored".into());
            continue;
        };
        let path = format!("webrtc.filters.{}", key.chars().take(64).collect::<String>());
        if !set(&mut filters, key, value, &path)? {
            warnings.push(format!("unknown key webrtc.filters.{} ignored", key.chars().take(64).collect::<String>()));
        }
    }
    Ok(filters)
}

#[cfg(test)]
mod tests {
    use crate::config::parse;

    fn filters(yaml: &str) -> super::WebRtcFilters {
        parse(&format!("webrtc:\n  filters:\n{yaml}")).unwrap().0.webrtc.filters
    }

    #[test]
    fn go2rtcs_example_is_read() {
        let f = filters(
            "    candidates: [192.168.1.123]\n    loopback: true\n    networks: [udp4, udp6, tcp4, tcp6]\n    interfaces: [eno1]\n    ips: [192.168.1.123, '::1']\n    udp_ports: [50000, 50100]\n",
        );
        assert_eq!(f.candidates, Some(vec!["192.168.1.123".parse().unwrap()]));
        assert_eq!((f.loopback, f.udp_ports), (Some(true), Some((50000, 50100))));
        assert_eq!(f.networks.as_deref(), Some(&["udp4".to_owned(), "udp6".into(), "tcp4".into(), "tcp6".into()][..]));
        assert_eq!(f.interfaces, Some(vec!["eno1".to_owned()]));
        assert_eq!(f.ips.map(|l| l.len()), Some(2));
        assert_eq!(parse("webrtc: {listen: ':0'}\n").unwrap().0.webrtc.filters, super::WebRtcFilters::default());
    }

    #[test]
    fn an_empty_list_is_a_list_and_an_absent_key_is_none() {
        assert_eq!(filters("    candidates: []\n").candidates, Some(Vec::new()));
        assert_eq!(filters("    candidates:\n").candidates, None);
        assert_eq!(filters("    networks: UDP4\n").networks, Some(vec!["udp4".to_owned()]));
    }

    #[test]
    fn every_key_is_bounded_and_refused_naming_itself() {
        let many: String = (0..=super::MAX_FILTER_ENTRIES).map(|i| format!("10.0.0.{i}, ")).collect();
        let long = "n".repeat(super::MAX_INTERFACE_NAME + 1);
        for (body, key) in [
            ("    candidates: [nothing]\n".to_owned(), "candidates"),
            (format!("    candidates: [{many}]\n"), "candidates"),
            ("    ips: [1.2.3]\n".to_owned(), "ips"),
            ("    loopback: maybe\n".to_owned(), "loopback"),
            ("    networks: [udp]\n".to_owned(), "networks"),
            ("    networks: [udp4, 5]\n".to_owned(), "networks"),
            (format!("    interfaces: ['{long}']\n"), "interfaces"),
            ("    interfaces: ['']\n".to_owned(), "interfaces"),
            ("    udp_ports: [50000]\n".to_owned(), "udp_ports"),
            ("    udp_ports: [0, 10]\n".to_owned(), "udp_ports"),
            ("    udp_ports: [60000, 50000]\n".to_owned(), "udp_ports"),
            ("    udp_ports: [1, 70000]\n".to_owned(), "udp_ports"),
            ("    udp_ports: 50000\n".to_owned(), "udp_ports"),
        ] {
            let error = parse(&format!("webrtc:\n  filters:\n{body}")).unwrap_err().to_string();
            assert!(error.contains(&format!("webrtc.filters.{key}")), "{body}: {error}");
        }
        let at_the_limit: String = (0..super::MAX_FILTER_ENTRIES).map(|i| format!("10.0.0.{i}, ")).collect();
        assert_eq!(
            filters(&format!("    ips: [{at_the_limit}]\n")).ips.map(|l| l.len()),
            Some(super::MAX_FILTER_ENTRIES)
        );
        assert!(parse("webrtc:\n  filters: [1]\n").is_err());
        assert!(parse("webrtc:\n  filters:\n    udp_ports: [50000, 50000]\n").is_ok(), "one port is a range");
    }

    #[test]
    fn the_candidates_are_bounded() {
        let list = |n: usize| (0..n).map(|i| format!("10.0.0.{i}")).collect::<Vec<_>>().join(", ");
        assert_eq!(parse(&format!("webrtc:\n  candidates: [{}]\n", list(32))).unwrap().0.webrtc.candidates.len(), 32);
        assert!(parse(&format!("webrtc:\n  candidates: [{}]\n", list(33))).is_err());
        let long = format!("{}.example.com:1", "a".repeat(250));
        assert!(parse(&format!("webrtc:\n  candidates: ['{long}']\n")).is_err());
        let go2rtcs =
            parse("webrtc:\n  candidates: ['216.58.210.174:8555', 'stun:8555', 'home.duckdns.org:8555']\n").unwrap();
        assert!(go2rtcs.1.is_empty());
        assert_eq!(go2rtcs.0.webrtc.candidates.len(), 3);
    }

    #[test]
    fn an_unknown_key_is_warned_about() {
        let (_, warnings) = parse("webrtc:\n  filters:\n    docker: true\n").unwrap();
        assert_eq!(warnings, ["unknown key webrtc.filters.docker ignored"]);
    }
}
