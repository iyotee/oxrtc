//! `rtsp.transports` (MediaMTX's `rtspTransports`, D78): how the media of an
//! RTSP session may travel.
//!
//! A list of `tcp`, `udp` and `multicast` (a single name is a list of one).
//! The server answers a `SETUP` with the first offer of the client's
//! `Transport` header that the list allows, and `461` when none is. Only
//! `tcp` runs today: a file that names `udp` or `multicast` is refused at
//! start and says which roadmap step brings it, so that it does not run with a
//! transport silently missing.

use std::fmt;

use serde_norway::Value;

use super::ConfigError;
use super::yaml::string_list;

/// How an RTSP session's media travel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RtspTransport {
    /// RTP interleaved in the RTSP connection.
    Tcp,
    /// RTP over UDP to the client.
    Udp,
    /// RTP over UDP to a multicast group.
    Multicast,
}

impl RtspTransport {
    /// The name the configuration uses.
    pub fn name(self) -> &'static str {
        match self {
            Self::Tcp => "tcp",
            Self::Udp => "udp",
            Self::Multicast => "multicast",
        }
    }
}

/// `rtsp.transports`: at least one, each at most once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RtspTransports(Vec<RtspTransport>);

impl Default for RtspTransports {
    /// TCP alone: what go2rtc's RTSP server speaks and what every reader of
    /// oxrtc has used so far.
    fn default() -> Self {
        Self(vec![RtspTransport::Tcp])
    }
}

impl fmt::Display for RtspTransports {
    /// `[tcp]`, as the configuration writes it.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names: Vec<&str> = self.0.iter().map(|t| t.name()).collect();
        write!(f, "[{}]", names.join(", "))
    }
}

impl RtspTransports {
    /// The transports, in the order the file lists them.
    pub fn iter(&self) -> impl Iterator<Item = RtspTransport> + '_ {
        self.0.iter().copied()
    }

    /// Whether `transport` is allowed.
    pub fn contains(&self, transport: RtspTransport) -> bool {
        self.0.contains(&transport)
    }
}

/// Most entries read: the three names, once each, and room for a repeat.
const MAX_ENTRIES: usize = 8;

/// `rtsp.transports`; an empty value is the default.
pub(super) fn transports(value: &Value, path: &str) -> Result<RtspTransports, ConfigError> {
    let entries = string_list(value, path)?;
    if entries.is_empty() {
        return Ok(RtspTransports::default());
    }
    if entries.len() > MAX_ENTRIES {
        return Err(ConfigError::Invalid(format!("{path}: at most {MAX_ENTRIES} entries")));
    }
    let mut listed = Vec::new();
    for (at, entry) in entries.iter().enumerate() {
        let transport = match entry.trim().to_ascii_lowercase().as_str() {
            "tcp" => RtspTransport::Tcp,
            "udp" => {
                return Err(ConfigError::Invalid(format!(
                    "{path}[{at}]: udp is not served yet (RTSP over UDP is the roadmap's F13S2); only tcp runs"
                )));
            }
            "multicast" => {
                return Err(ConfigError::Invalid(format!(
                    "{path}[{at}]: multicast is not served yet (RTSP multicast is the roadmap's F13S4); only tcp runs"
                )));
            }
            _ => return Err(ConfigError::Invalid(format!("{path}[{at}]: expected tcp, udp or multicast"))),
        };
        if !listed.contains(&transport) {
            listed.push(transport);
        }
    }
    Ok(RtspTransports(listed))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Result<RtspTransports, String> {
        let value: Value = serde_norway::from_str(text).unwrap();
        transports(&value, "rtsp.transports").map_err(|e| e.to_string())
    }

    #[test]
    fn tcp_alone_is_the_default_and_a_name_is_a_list_of_one() {
        assert_eq!(RtspTransports::default().to_string(), "[tcp]");
        assert_eq!(read("tcp").unwrap(), RtspTransports::default());
        assert_eq!(read("[TCP, tcp]").unwrap(), RtspTransports::default(), "case is not meaning, a repeat is one");
        assert_eq!(read("~").unwrap(), RtspTransports::default());
        assert_eq!(read("[]").unwrap(), RtspTransports::default());
    }

    #[test]
    fn udp_and_multicast_say_which_step_brings_them() {
        let udp = read("[tcp, udp]").unwrap_err();
        assert!(udp.contains("rtsp.transports[1]") && udp.contains("F13S2"), "{udp}");
        let multicast = read("multicast").unwrap_err();
        assert!(multicast.contains("rtsp.transports[0]") && multicast.contains("F13S4"), "{multicast}");
    }

    #[test]
    fn an_unknown_name_and_a_long_list_are_refused_without_quoting_them() {
        let bad = read("[sctp]").unwrap_err();
        assert!(bad.contains("rtsp.transports[0]") && !bad.contains("sctp"), "{bad}");
        let long = format!("[{}]", ["tcp"; MAX_ENTRIES + 1].join(","));
        assert!(read(&long).unwrap_err().contains("at most"), "{long}");
        assert!(read("{a: b}").is_err());
    }
}
