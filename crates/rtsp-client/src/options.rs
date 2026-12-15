//! The options of a camera source that say how it is read, decided without
//! any I/O: `#transport` and `#backchannel` (go2rtc's spellings, and the names of
//! MediaMTX's `rtspTransport`); `#media` is the core's `MediaFilter`.
//!
//! An option that is well formed but not done yet is refused as
//! [`SpecError::Unsupported`] with the step that brings it, so a file that
//! names it fails when the stream is created and never plays on something
//! else.

use std::fmt;

use oxrtc_core::{SourceSpec, SpecError, spec::redact};
use url::Url;

/// How a camera's RTP reaches this client (`#transport=`, and the file's
/// `rtsp.client.transport` for a source that says nothing).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ClientTransport {
    /// Interleaved in the RTSP connection (go2rtc's default, and what the
    /// owner's cameras need).
    #[default]
    Tcp,
    /// UDP unicast.
    Udp,
    /// UDP multicast.
    Multicast,
    /// UDP, then TCP when the camera sends nothing over it (MediaMTX's
    /// `automatic`).
    Auto,
}

impl ClientTransport {
    /// The names a file or a fragment may use, in the order they are listed in
    /// messages.
    pub const CHOICES: [&'static str; 4] = ["tcp", "udp", "multicast", "auto"];

    /// The choice named `text` (MediaMTX's `automatic` too), any case.
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "tcp" => Some(Self::Tcp),
            "udp" => Some(Self::Udp),
            "multicast" => Some(Self::Multicast),
            "auto" | "automatic" => Some(Self::Auto),
            _ => None,
        }
    }

    /// Its name, as `/api/streams` and the file spell it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Tcp => "tcp",
            Self::Udp => "udp",
            Self::Multicast => "multicast",
            Self::Auto => "auto",
        }
    }

    /// Whether this client does it yet, else the step that makes it.
    pub fn pending(self) -> Option<&'static str> {
        match self {
            Self::Tcp | Self::Udp | Self::Auto => None,
            Self::Multicast => Some("F13C4"),
        }
    }
}

/// How a source read over UDP binds its ports and holds its packets
/// (`rtsp.client.udp_ports`, `udp_read_buffer_kib`, `udp_reorder_ms`, and the automatic
/// transport's `udp_silence_ms` and `udp_grace_ms`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UdpSettings {
    /// The local ports, both ends included: an even one for RTP, the next for RTCP.
    pub ports: (u16, u16),
    /// The receive buffer asked of the OS for each socket, in KiB; 0 leaves the OS's.
    pub read_buffer_kib: u32,
    /// How long a gap is waited for, in milliseconds; 0 holds nothing.
    pub reorder_ms: u32,
    /// How long the automatic transport lets a UDP session send nothing,
    /// after PLAY, before it reads over TCP (MediaMTX's 3 s, measured).
    pub silence_ms: u32,
    /// After how long without a UDP packet the automatic transport also opens
    /// a TCP session, the first of the two to deliver being kept; 0 never does.
    pub grace_ms: u32,
}

impl Default for UdpSettings {
    fn default() -> Self {
        Self { ports: (32768, 60999), read_buffer_kib: 4096, reorder_ms: 50, silence_ms: 3000, grace_ms: 750 }
    }
}

/// What a source asked for: RTP over one of the transports, or the whole RTSP
/// connection tunnelled in a WebSocket (go2rtc's `#transport=ws://...`).
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Transport {
    Rtp(ClientTransport),
    /// The `ws://` or `wss://` address of the tunnel.
    WebSocket(Url),
}

impl Transport {
    /// The transport's name, the RTP one or `ws`.
    #[cfg(test)]
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::Rtp(transport) => transport.as_str(),
            Self::WebSocket(_) => "ws",
        }
    }
}

impl fmt::Debug for Transport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Rtp(transport) => write!(f, "Rtp({transport:?})"),
            // A tunnel's address may carry a token.
            Self::WebSocket(url) => write!(f, "WebSocket({})", redact(url.as_str())),
        }
    }
}

fn invalid(reason: impl Into<String>) -> SpecError {
    SpecError::Invalid(reason.into())
}

/// The transport of a source: its `#transport`, else the file's default.
pub(crate) fn transport(spec: &SourceSpec, default: ClientTransport) -> Result<Transport, SpecError> {
    let choice = match spec.fragment("transport") {
        None => Transport::Rtp(default),
        Some(value) if value.starts_with("ws://") || value.starts_with("wss://") => {
            let url = Url::parse(value).map_err(|e| invalid(format!("#transport: not a WebSocket address: {e}")))?;
            if url.host_str().is_none_or(str::is_empty) {
                return Err(invalid("#transport: the WebSocket address has no host"));
            }
            Transport::WebSocket(url)
        }
        Some(value) => match ClientTransport::parse(value) {
            Some(transport) => Transport::Rtp(transport),
            None => {
                return Err(invalid(format!(
                    "#transport must be one of {} or a ws:// or wss:// address",
                    ClientTransport::CHOICES.join(", ")
                )));
            }
        },
    };
    match &choice {
        Transport::Rtp(transport) => match transport.pending() {
            Some(step) => Err(SpecError::Unsupported(format!(
                "#transport={} is not done yet (step {step}); this client reads over TCP",
                transport.as_str()
            ))),
            None => Ok(choice),
        },
        Transport::WebSocket(_) => Err(SpecError::Unsupported(
            "#transport=ws:// is not done yet (step F13T2); this client reads over TCP".into(),
        )),
    }
}

/// `#any_port` (MediaMTX's `rtspAnyPort`): the camera's datagrams are taken
/// from any port of its address, for the cameras that omit `server_port` or
/// send from another port than they announce. Off unless written; only a
/// source that reads over UDP can ask for it.
pub(crate) fn any_port(spec: &SourceSpec, transport: &Transport) -> Result<bool, SpecError> {
    let on = match spec.fragment("any_port") {
        None | Some("0" | "false") => false,
        Some("" | "1" | "true") => true,
        Some(_) => return Err(invalid("#any_port must be 0 or 1")),
    };
    let udp = matches!(transport, Transport::Rtp(ClientTransport::Udp | ClientTransport::Auto));
    if on && !udp {
        return Err(invalid("#any_port is for #transport=udp"));
    }
    Ok(on)
}

/// `#backchannel`: go2rtc asks the camera for its speaker with `=1` (and,
/// with no `#` option at all, by default). Here a speaker is F12's, so `0`
/// (what go2rtc files carry for cameras that choke on it) is accepted and
/// changes nothing, and `1` is refused naming the step.
pub(crate) fn backchannel(spec: &SourceSpec) -> Result<(), SpecError> {
    match spec.fragment("backchannel") {
        None | Some("" | "0" | "false") => Ok(()),
        Some("1" | "true") => Err(SpecError::Unsupported(
            "#backchannel=1 is not done yet (step F12): the camera's speaker is not asked for".into(),
        )),
        Some(_) => Err(invalid("#backchannel must be 0 or 1")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(raw: &str) -> SourceSpec {
        SourceSpec::parse(raw).unwrap()
    }

    #[test]
    fn transports_are_named_and_the_unknown_ones_list_the_choices() {
        assert_eq!(transport(&spec("rtsp://c/x"), ClientTransport::Tcp), Ok(Transport::Rtp(ClientTransport::Tcp)));
        assert_eq!(transport(&spec("rtsp://c/x#transport=tcp"), ClientTransport::Tcp).unwrap().name(), "tcp");
        assert_eq!(transport(&spec("rtsp://c/x#transport=TCP"), ClientTransport::Tcp).unwrap().name(), "tcp");
        for bad in ["rtsp://c/x#transport=", "rtsp://c/x#transport=sctp", "rtsp://c/x#transport=tcp,udp"] {
            let Err(SpecError::Invalid(why)) = transport(&spec(bad), ClientTransport::Tcp) else { panic!("{bad}") };
            assert!(why.contains("tcp, udp, multicast, auto"), "{why}");
        }
    }

    #[test]
    fn what_is_not_done_yet_says_which_step_brings_it() {
        for (raw, step) in [
            ("rtsp://c/x#transport=multicast", "F13C4"),
            ("rtsp://c/x#transport=ws://h/p", "F13T2"),
            ("rtsp://c/x#transport=wss://h/p?k=1", "F13T2"),
        ] {
            let Err(SpecError::Unsupported(why)) = transport(&spec(raw), ClientTransport::Tcp) else { panic!("{raw}") };
            assert!(why.contains(step), "{raw}: {why}");
        }
        // The file's default is held to the same: it may not play on another.
        let Err(SpecError::Unsupported(why)) = transport(&spec("rtsp://c/x"), ClientTransport::Multicast) else {
            panic!()
        };
        assert!(why.contains("F13C4"), "{why}");
        assert_eq!(transport(&spec("rtsp://c/x#transport=tcp"), ClientTransport::Multicast).unwrap().name(), "tcp");
        assert_eq!(transport(&spec("rtsp://c/x#transport=udp"), ClientTransport::Tcp).unwrap().name(), "udp");
        assert_eq!(transport(&spec("rtsp://c/x"), ClientTransport::Udp).unwrap().name(), "udp");
    }

    #[test]
    fn auto_is_done_and_media_mtx_s_word_for_it_is_taken() {
        for raw in ["rtsp://c/x#transport=auto", "rtsp://c/x#transport=AUTOMATIC"] {
            assert_eq!(transport(&spec(raw), ClientTransport::Tcp).unwrap().name(), "auto", "{raw}");
        }
        assert_eq!(transport(&spec("rtsp://c/x"), ClientTransport::Auto).unwrap().name(), "auto");
        let udp_fragment = any_port(&spec("rtsp://c/x#any_port"), &Transport::Rtp(ClientTransport::Auto));
        assert_eq!(udp_fragment, Ok(true), "the UDP attempt of an auto source may ask for any_port");
    }

    #[test]
    fn a_websocket_address_must_be_one() {
        for bad in ["rtsp://c/x#transport=ws://", "rtsp://c/x#transport=wss://[zz]/", "rtsp://c/x#transport=ws://:80/"]
        {
            assert!(matches!(transport(&spec(bad), ClientTransport::Tcp), Err(SpecError::Invalid(_))), "{bad}");
        }
    }

    #[test]
    fn a_tunnel_address_is_not_shown_raw() {
        let url = Url::parse("ws://user:hunter2@host/p?token=abc").unwrap();
        let shown = format!("{:?}", Transport::WebSocket(url));
        assert!(!shown.contains("hunter2") && !shown.contains("abc"), "{shown}");
    }

    #[test]
    fn any_port_is_off_unless_written_and_belongs_to_udp() {
        let udp = Transport::Rtp(ClientTransport::Udp);
        let tcp = Transport::Rtp(ClientTransport::Tcp);
        assert_eq!(any_port(&spec("rtsp://c/x"), &tcp), Ok(false));
        assert_eq!(any_port(&spec("rtsp://c/x"), &udp), Ok(false));
        for on in ["rtsp://c/x#any_port", "rtsp://c/x#any_port=1", "rtsp://c/x#any_port=true"] {
            assert_eq!(any_port(&spec(on), &udp), Ok(true), "{on}");
            assert!(matches!(any_port(&spec(on), &tcp), Err(SpecError::Invalid(_))), "{on} over TCP");
        }
        assert_eq!(any_port(&spec("rtsp://c/x#any_port=0"), &tcp), Ok(false));
        assert!(matches!(any_port(&spec("rtsp://c/x#any_port=maybe"), &udp), Err(SpecError::Invalid(_))));
    }

    #[test]
    fn backchannel_zero_is_accepted_and_one_is_refused_naming_f12() {
        for ok in ["rtsp://c/x", "rtsp://c/x#backchannel=0", "rtsp://c/x#backchannel=false", "rtsp://c/x#backchannel"] {
            assert_eq!(backchannel(&spec(ok)), Ok(()), "{ok}");
        }
        for step in ["rtsp://c/x#backchannel=1", "rtsp://c/x#backchannel=true"] {
            let Err(SpecError::Unsupported(why)) = backchannel(&spec(step)) else { panic!("{step}") };
            assert!(why.contains("F12"), "{why}");
        }
        assert!(matches!(backchannel(&spec("rtsp://c/x#backchannel=2")), Err(SpecError::Invalid(_))));
    }
}
