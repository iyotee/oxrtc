//! MediaMTX 1.21.3's `/metrics`, name for name and label for label.
//!
//! A Grafana board or alert written against MediaMTX reads oxrtc's page
//! unchanged: the same families (`paths`, `paths_readers`,
//! `rtsp_sessions_inbound_bytes`, `srt_conns_ms_rtt`, ...), the same label
//! keys (`name`, `state`, `readerType`, `id`, `path`, `remoteAddr`, `pos`,
//! `type`), the section comments, the deprecated duplicates and the zero
//! row with no labels where a family has no item.
//!
//! The adapter in the binary (F21O3) fills an [`Input`] from the sessions
//! of the observatory; nothing here knows a protocol. A section's rows are
//! data (`table.rs`): a kind of session a later lane adds is a row.
//!
//! What differs from MediaMTX, on purpose: families are written together
//! (MediaMTX interleaves them per item, which a typed page cannot do),
//! every family has `# HELP` and `# TYPE`, label values are escaped (MediaMTX
//! writes them raw, so a path named `a"b` breaks its page), and a filter that
//! matches nothing writes no title comments.

mod paths;
mod render;
mod table;

pub use render::render;

/// A part of MediaMTX's page, named by the `type=` query.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    /// `paths`.
    Paths,
    /// `forward_dests`.
    ForwardDests,
    /// `hls_sessions`.
    HlsSession,
    /// `hls_muxers`.
    HlsMuxer,
    /// `rtsp_conns`.
    RtspConn,
    /// `rtsp_sessions`.
    RtspSession,
    /// `rtsps_conns`.
    RtspsConn,
    /// `rtsps_sessions`.
    RtspsSession,
    /// `rtmp_conns`.
    RtmpConn,
    /// `rtmps_conns`.
    RtmpsConn,
    /// `srt_conns`.
    SrtConn,
    /// `webrtc_sessions`.
    WebrtcSession,
    /// `moq_sessions`.
    MoqSession,
}

impl Section {
    /// Every section, in the order MediaMTX writes them.
    pub const ALL: [Self; 13] = [
        Self::Paths,
        Self::ForwardDests,
        Self::HlsSession,
        Self::HlsMuxer,
        Self::RtspConn,
        Self::RtspSession,
        Self::RtspsConn,
        Self::RtspsSession,
        Self::RtmpConn,
        Self::RtmpsConn,
        Self::SrtConn,
        Self::WebrtcSession,
        Self::MoqSession,
    ];

    /// The value of `type=` that picks this section.
    #[must_use]
    pub const fn type_name(self) -> &'static str {
        match self {
            Self::Paths => "paths",
            Self::ForwardDests => "forward_dests",
            Self::HlsSession => "hls_sessions",
            Self::HlsMuxer => "hls_muxers",
            Self::RtspConn => "rtsp_conns",
            Self::RtspSession => "rtsp_sessions",
            Self::RtspsConn => "rtsps_conns",
            Self::RtspsSession => "rtsps_sessions",
            Self::RtmpConn => "rtmp_conns",
            Self::RtmpsConn => "rtmps_conns",
            Self::SrtConn => "srt_conns",
            Self::WebrtcSession => "webrtc_sessions",
            Self::MoqSession => "moq_sessions",
        }
    }

    /// The section a `type=` value names.
    #[must_use]
    pub fn from_type_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.type_name() == name)
    }

    /// The name of the query parameter that filters this section.
    #[must_use]
    pub const fn filter_name(self) -> &'static str {
        match self {
            Self::Paths => "path",
            Self::ForwardDests => "forward_dest",
            Self::HlsSession => "hls_session",
            Self::HlsMuxer => "hls_muxer",
            Self::RtspConn => "rtsp_conn",
            Self::RtspSession => "rtsp_session",
            Self::RtspsConn => "rtsps_conn",
            Self::RtspsSession => "rtsps_session",
            Self::RtmpConn => "rtmp_conn",
            Self::RtmpsConn => "rtmps_conn",
            Self::SrtConn => "srt_conn",
            Self::WebrtcSession => "webrtc_session",
            Self::MoqSession => "moq_session",
        }
    }
}

/// One number of a record.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Num {
    /// A count.
    Int(u64),
    /// A rate, a jitter, a round-trip time.
    Float(f64),
}

/// One session or connection of a [`Section`].
#[derive(Clone, Debug)]
pub struct Record {
    /// Which section it belongs to (never `Paths` or `ForwardDests`).
    pub section: Section,
    /// Its id: what `id` carries and what `*_session=`/`*_conn=` match.
    pub id: String,
    /// The path (stream) it reads or publishes; for an HLS muxer, its name.
    pub path: String,
    /// `state`: `read`, `publish`, `idle`...
    pub state: String,
    /// `remoteAddr`.
    pub remote_addr: String,
    /// Its numbers, keyed by the metric's suffix (`inbound_bytes`,
    /// `inbound_rtp_packets_jitter`, `ms_rtt`...). A missing key is 0.
    pub values: Vec<(&'static str, Num)>,
}

/// A path (stream) of MediaMTX's `paths`.
#[derive(Clone, Debug, Default)]
pub struct PathItem {
    /// `name`.
    pub name: String,
    /// `state="ready"` or `"notReady"`.
    pub ready: bool,
    /// The `readerType` of each reader (`rtspSession`, `hlsMuxer`...), one
    /// entry per reader.
    pub readers: Vec<String>,
    /// Bytes received from the source.
    pub inbound_bytes: u64,
    /// Bytes sent to readers.
    pub outbound_bytes: u64,
    /// Frames the source sent that could not be read.
    pub inbound_frames_in_error: u64,
}

/// A forward destination of a path.
#[derive(Clone, Debug, Default)]
pub struct ForwardItem {
    /// The path it forwards.
    pub path: String,
    /// Its id.
    pub id: String,
    /// Its position in the path's list.
    pub pos: u32,
    /// `state`.
    pub state: String,
    /// `type` (`rtsp`, `rtmp`, `srt`...).
    pub kind: String,
    /// The deprecated `protocol` label.
    pub protocol: String,
    /// Bytes sent.
    pub outbound_bytes: u64,
}

/// What a page of MediaMTX's is made from.
#[derive(Clone, Debug, Default)]
pub struct Input {
    /// The paths.
    pub paths: Vec<PathItem>,
    /// The forward destinations.
    pub forwards: Vec<ForwardItem>,
    /// Every session and connection, of any section.
    pub records: Vec<Record>,
    /// The sections whose server exists (MediaMTX writes a section only
    /// when its server is on). `Paths` and `ForwardDests` need not be
    /// listed.
    pub enabled: Vec<Section>,
}

#[cfg(test)]
mod tests;
