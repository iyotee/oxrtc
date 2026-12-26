//! `rtsp.transports` (MediaMTX's `rtspTransports`, D78): how the media of an
//! RTSP session may travel.
//!
//! A list of `tcp`, `udp` and `multicast` (a single name is a list of one).
//! The server answers a `SETUP` with the first offer of the client's
//! `Transport` header that the list allows, and `461` when none is. Only
//! `tcp` and `udp` run (`udp` needs `rtsp.udp_listen`, F13S2); a file that names `multicast` is refused at
//! start and says which roadmap step brings it, so that it does not run with a
//! transport silently missing.

use std::fmt;

use serde_norway::Value;

use super::yaml::string_list;
use super::{ConfigError, RtspSection};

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
            "udp" => RtspTransport::Udp,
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

/// `rtsp.udp_listen` and `rtsp.transports` have to agree: UDP is served when
/// both say so. A listen address with no `transports` key makes it `[tcp,
/// udp]` (the operator who says where the sockets are wants them used); one
/// with a `transports` that leaves `udp` out, or `udp` with nowhere to
/// listen, is a mistake that says which key to change.
pub(super) fn udp_agrees(rtsp: &mut RtspSection, transports_given: bool) -> Result<(), ConfigError> {
    let listed = rtsp.transports.contains(RtspTransport::Udp);
    match (rtsp.udp_listen.is_some(), transports_given, listed) {
        (true, false, _) => rtsp.transports = RtspTransports(vec![RtspTransport::Tcp, RtspTransport::Udp]),
        (true, true, false) => {
            return Err(ConfigError::Invalid(
                "rtsp.udp_listen is set but rtsp.transports does not list udp: add it, or drop rtsp.udp_listen".into(),
            ));
        }
        (false, _, true) => {
            return Err(ConfigError::Invalid(
                "rtsp.transports lists udp but rtsp.udp_listen is not set: it says where the RTP socket listens \
                 (MediaMTX's rtpAddress, the RTCP socket takes the next port)"
                    .into(),
            ));
        }
        _ => {}
    }
    Ok(())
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
    fn udp_is_a_name_and_multicast_says_which_step_brings_it() {
        assert_eq!(read("[tcp, udp]").unwrap().to_string(), "[tcp, udp]");
        assert_eq!(read("udp").unwrap().to_string(), "[udp]");
        let multicast = read("multicast").unwrap_err();
        assert!(multicast.contains("rtsp.transports[0]") && multicast.contains("F13S4"), "{multicast}");
    }

    fn agree(listen: Option<&str>, transports: Option<&str>) -> Result<String, String> {
        let mut rtsp = RtspSection { udp_listen: listen.map(str::to_owned), ..RtspSection::default() };
        if let Some(text) = transports {
            rtsp.transports = read(text)?;
        }
        udp_agrees(&mut rtsp, transports.is_some()).map_err(|e| e.to_string())?;
        Ok(rtsp.transports.to_string())
    }

    #[test]
    fn udp_listen_and_transports_agree_or_say_which_to_change() {
        assert_eq!(agree(None, None).unwrap(), "[tcp]");
        assert_eq!(agree(Some(":8000"), None).unwrap(), "[tcp, udp]", "a listen address alone turns UDP on");
        assert_eq!(agree(Some(":8000"), Some("[udp, tcp]")).unwrap(), "[udp, tcp]", "the file's order is kept");
        let off = agree(Some(":8000"), Some("tcp")).unwrap_err();
        assert!(off.contains("rtsp.udp_listen") && off.contains("rtsp.transports"), "{off}");
        let nowhere = agree(None, Some("[tcp, udp]")).unwrap_err();
        assert!(nowhere.contains("rtsp.udp_listen is not set"), "{nowhere}");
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
