//! The action and protocol names of the authorization contract (F20-AUTH
//! plan 3.2), as the route table speaks them.
//!
//! STOPGAP: the contract itself is F20A1's (`oxrtc_core::auth`), which has not
//! landed. These two enums carry the names, in the order and with the wire
//! spellings 3.2 fixes, so that the table is written once. When F20A1 lands
//! this file is deleted and `table.rs` imports `oxrtc_core::auth::{Action,
//! Protocol}` (same variants, same `as_str`, `parse` and `needs_path`).

/// What a credential may be allowed to do. MediaMTX's six names come first;
/// `Streams`, `Config`, `Talk` and `Record` are oxrtc's.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Action {
    /// Send media into a stream.
    Publish,
    /// Receive a stream's media.
    Read,
    /// Play a recording back.
    Playback,
    /// The control API as a whole.
    Api,
    /// The metrics listener.
    Metrics,
    /// The profiler.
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
    /// Every action, in the contract's order.
    pub const ALL: [Self; 10] = [
        Self::Publish,
        Self::Read,
        Self::Playback,
        Self::Api,
        Self::Metrics,
        Self::Pprof,
        Self::Streams,
        Self::Config,
        Self::Talk,
        Self::Record,
    ];

    /// The name a configuration file and a backend use.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Publish => "publish",
            Self::Read => "read",
            Self::Playback => "playback",
            Self::Api => "api",
            Self::Metrics => "metrics",
            Self::Pprof => "pprof",
            Self::Streams => "streams",
            Self::Config => "config",
            Self::Talk => "talk",
            Self::Record => "record",
        }
    }

    /// The action `name` spells, if any.
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|action| action.as_str() == name)
    }

    /// Whether the action is granted per stream name.
    pub const fn needs_path(self) -> bool {
        matches!(self, Self::Publish | Self::Read | Self::Playback | Self::Streams | Self::Talk | Self::Record)
    }
}

/// The protocol a request arrives by, as a permission may restrict it.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Protocol {
    /// RTSP.
    Rtsp,
    /// RTMP.
    Rtmp,
    /// HLS.
    Hls,
    /// WebRTC (WHIP, WHEP, the socket's `webrtc` messages).
    Webrtc,
    /// SRT.
    Srt,
    /// Media over QUIC.
    Moq,
    /// Progressive MP4, MJPEG, JPEG, MSE over the socket, and the API itself.
    Http,
}

impl Protocol {
    /// The name a backend receives (`http` is oxrtc's own).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Rtsp => "rtsp",
            Self::Rtmp => "rtmp",
            Self::Hls => "hls",
            Self::Webrtc => "webrtc",
            Self::Srt => "srt",
            Self::Moq => "moq",
            Self::Http => "http",
        }
    }
}
