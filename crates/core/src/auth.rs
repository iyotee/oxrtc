//! The contract of authentication v2 (F20, `docs/AUTH.md`): one question every
//! listener asks, one answer it obeys.
//!
//! A listener reads what its protocol carries (a Basic header, a Digest
//! response, a token in a query, a stream-id), builds an [`AuthRequest`] and
//! asks an [`Authorizer`]. The answer is a [`Grant`] (what this client may do,
//! until when) or a [`Denied`] (why not, how long to wait before saying so,
//! whether to send a challenge). The listener never compares a credential
//! itself: `authorize` is the only place a decision is made.
//!
//! This module knows no protocol's wire and no user database; the engine that
//! decides lives in `oxrtc-auth`. It sits beside [`crate::authz`], the older
//! synchronous question the ingest admission asks (one publish credential, one
//! read credential): that one is replaced by an adapter over this trait when
//! the listeners are wired (F20A5, F20P1), and not before, so that no
//! listener changes behaviour in the step that introduces the contract.

mod grant;
mod ipnet;
mod request;

pub use grant::{AllowAll, Authorizer, Challenge, Denied, DenyKind, Grant, REFUSAL_PAUSE, Scope};
pub use ipnet::{IpNet, IpNetError, IpNets, IpNetsError, MAX_ENTRY_BYTES, MAX_NETWORKS};
pub use request::{AuthRequest, Credentials, DigestAlgorithm, DigestResponse};

/// The realm every challenge names.
pub const REALM: &str = "oxrtc";

/// What a client asks to do. MediaMTX's six names come first; the other four
/// are oxrtc's.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub enum Action {
    /// Send media into a stream.
    Publish,
    /// Receive a stream's media.
    Read,
    /// Play back recordings.
    Playback,
    /// The control API.
    Api,
    /// The metrics endpoint.
    Metrics,
    /// The profiler endpoint.
    Pprof,
    /// Add, change or delete the streams a path names.
    Streams,
    /// Read or write the configuration file.
    Config,
    /// Two-way audio to a camera.
    Talk,
    /// Start, stop or delete recordings.
    Record,
}

impl Action {
    /// Every action, in the order of the contract.
    pub const ALL: [Action; 10] = [
        Action::Publish,
        Action::Read,
        Action::Playback,
        Action::Api,
        Action::Metrics,
        Action::Pprof,
        Action::Streams,
        Action::Config,
        Action::Talk,
        Action::Record,
    ];

    /// The name in the configuration, in a token's claim and in a backend's
    /// payload.
    pub const fn as_str(self) -> &'static str {
        match self {
            Action::Publish => "publish",
            Action::Read => "read",
            Action::Playback => "playback",
            Action::Api => "api",
            Action::Metrics => "metrics",
            Action::Pprof => "pprof",
            Action::Streams => "streams",
            Action::Config => "config",
            Action::Talk => "talk",
            Action::Record => "record",
        }
    }

    /// The action a name stands for; exact, lower case.
    pub fn parse(name: &str) -> Option<Action> {
        Action::ALL.into_iter().find(|action| action.as_str() == name)
    }

    /// Whether the action names a stream (`false`: the path is always "").
    pub const fn needs_path(self) -> bool {
        matches!(
            self,
            Action::Publish | Action::Read | Action::Playback | Action::Streams | Action::Talk | Action::Record
        )
    }

    /// Whether holding `self` lets a client do `requested`. An action covers
    /// itself; `api` also covers `streams`, `config`, `talk` and `record`
    /// (the API is how those are done), and nothing else: MediaMTX's `api`
    /// grants neither `read` nor `publish`, `metrics` nor `pprof`.
    pub const fn covers(self, requested: Action) -> bool {
        if self as u8 == requested as u8 {
            return true;
        }
        matches!(self, Action::Api)
            && matches!(requested, Action::Streams | Action::Config | Action::Talk | Action::Record)
    }
}

/// The protocol a request came through.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub enum Protocol {
    /// RTSP, any transport.
    Rtsp,
    /// RTMP and its tunnels.
    Rtmp,
    /// HLS.
    Hls,
    /// WebRTC (WHIP, WHEP, the signalling WebSocket).
    Webrtc,
    /// SRT.
    Srt,
    /// Media over QUIC.
    Moq,
    /// Progressive MP4, MJPEG, JPEG, MSE over `/api/ws`, the API itself.
    Http,
}

impl Protocol {
    /// Every protocol.
    pub const ALL: [Protocol; 7] =
        [Protocol::Rtsp, Protocol::Rtmp, Protocol::Hls, Protocol::Webrtc, Protocol::Srt, Protocol::Moq, Protocol::Http];

    /// The name in the configuration and the one MediaMTX's backend receives
    /// (`http` is oxrtc's own).
    pub const fn as_str(self) -> &'static str {
        match self {
            Protocol::Rtsp => "rtsp",
            Protocol::Rtmp => "rtmp",
            Protocol::Hls => "hls",
            Protocol::Webrtc => "webrtc",
            Protocol::Srt => "srt",
            Protocol::Moq => "moq",
            Protocol::Http => "http",
        }
    }

    /// The protocol a name stands for; exact, lower case.
    pub fn parse(name: &str) -> Option<Protocol> {
        Protocol::ALL.into_iter().find(|protocol| protocol.as_str() == name)
    }

    /// What a backend's payload carries for `action` on this protocol: the
    /// name, and `""` for the actions that belong to no media protocol
    /// (MediaMTX sends `""` for `api`, `metrics` and `pprof`; `config` is the
    /// same kind of request).
    pub const fn wire(self, action: Action) -> &'static str {
        match action {
            Action::Api | Action::Metrics | Action::Pprof | Action::Config => "",
            _ => self.as_str(),
        }
    }
}

#[cfg(test)]
mod tests;
