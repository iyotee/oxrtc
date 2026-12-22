//! MediaMTX 1.21.3's metric families as data (`internal/metrics/metrics.go`).
//!
//! One [`Def`] per section; a lane that adds a kind of session adds a row
//! here (a suffix and what it is), never code. The rows below were
//! generated from the source of the reference's `onMetrics` and checked
//! against a recorded scrape (`tests/compat_fixture.rs`).

use super::Section;

/// A label MediaMTX puts on a section's samples.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Label {
    /// `id`.
    Id,
    /// `path`.
    Path,
    /// `state`.
    State,
    /// `remoteAddr` (deprecated by MediaMTX, kept).
    Remote,
    /// `name`: the path again, for the HLS muxers.
    Name,
}

impl Label {
    /// The label's name on the page.
    pub(super) const fn key(self) -> &'static str {
        match self {
            Self::Id => "id",
            Self::Path => "path",
            Self::State => "state",
            Self::Remote => "remoteAddr",
            Self::Name => "name",
        }
    }
}

/// One metric of a section: `prefix` + `_` + `suffix` (the bare prefix for
/// the empty suffix, the `1` that says the item exists).
#[derive(Clone, Copy, Debug)]
pub(super) struct Row {
    /// The end of the metric name, and the key of the value in a record.
    pub(super) suffix: &'static str,
    /// Written as a float (jitter, rates, round-trip time).
    pub(super) float: bool,
    /// A gauge; the rest are counters.
    pub(super) gauge: bool,
    /// A deprecated duplicate: the suffix whose value it repeats.
    pub(super) from: &'static str,
}

impl Row {
    const fn new(suffix: &'static str, float: bool, gauge: bool) -> Self {
        Self { suffix, float, gauge, from: "" }
    }

    const fn alias(suffix: &'static str, from: &'static str, float: bool) -> Self {
        Self { suffix, float, gauge: float, from }
    }

    /// The key a value is looked up by.
    pub(super) const fn source(&self) -> &'static str {
        if self.from.is_empty() { self.suffix } else { self.from }
    }
}

/// One section of the page.
#[derive(Debug)]
pub(super) struct Def {
    pub(super) section: Section,
    pub(super) prefix: &'static str,
    pub(super) title: &'static str,
    /// Comment lines under the title.
    pub(super) notes: &'static [&'static str],
    /// In the order MediaMTX's own sort gives them (by key).
    pub(super) labels: &'static [Label],
    pub(super) rows: &'static [Row],
    /// The title and rows of the deprecated copy, when there is one.
    pub(super) deprecated: Option<(&'static str, &'static [Row])>,
}

const REMOTE_NOTE: &[&str] = &["The remoteAddr label is deprecated."];
const SESSION: &[Label] = &[Label::Id, Label::Path, Label::Remote, Label::State];

/// Rows of `hls_sessions`, in MediaMTX's order.
const HLS_SESSIONS: &[Row] = &[Row::new("", false, true), Row::new("outbound_bytes", false, false)];
/// Rows of `hls_muxers`, in MediaMTX's order.
const HLS_MUXERS: &[Row] = &[
    Row::new("", false, true),
    Row::new("outbound_bytes", false, false),
    Row::new("outbound_frames_discarded", false, false),
];
/// Deprecated rows of `hls_muxers`: aliases of the rows above.
const HLS_MUXERS_DEPRECATED: &[Row] = &[Row::alias("bytes_sent", "outbound_bytes", false)];
/// Rows of `rtsp_conns`, in MediaMTX's order.
const RTSP_CONNS: &[Row] =
    &[Row::new("", false, true), Row::new("inbound_bytes", false, false), Row::new("outbound_bytes", false, false)];
/// Deprecated rows of `rtsp_conns`: aliases of the rows above.
const RTSP_CONNS_DEPRECATED: &[Row] =
    &[Row::alias("bytes_received", "inbound_bytes", false), Row::alias("bytes_sent", "outbound_bytes", false)];
/// Rows of `rtsp_sessions`, in MediaMTX's order.
const RTSP_SESSIONS: &[Row] = &[
    Row::new("", false, true),
    Row::new("inbound_bytes", false, false),
    Row::new("inbound_rtp_packets", false, false),
    Row::new("inbound_rtp_packets_lost", false, false),
    Row::new("inbound_rtp_packets_in_error", false, false),
    Row::new("inbound_rtp_packets_jitter", true, true),
    Row::new("inbound_rtcp_packets", false, false),
    Row::new("inbound_rtcp_packets_in_error", false, false),
    Row::new("outbound_bytes", false, false),
    Row::new("outbound_rtp_packets", false, false),
    Row::new("outbound_rtp_packets_reported_lost", false, false),
    Row::new("outbound_rtp_packets_discarded", false, false),
    Row::new("outbound_rtcp_packets", false, false),
];
/// Deprecated rows of `rtsp_sessions`: aliases of the rows above.
const RTSP_SESSIONS_DEPRECATED: &[Row] = &[
    Row::alias("bytes_received", "inbound_bytes", false),
    Row::alias("bytes_sent", "outbound_bytes", false),
    Row::alias("rtp_packets_received", "inbound_rtp_packets", false),
    Row::alias("rtp_packets_sent", "outbound_rtp_packets", false),
    Row::alias("rtp_packets_lost", "inbound_rtp_packets_lost", false),
    Row::alias("rtp_packets_in_error", "inbound_rtp_packets_in_error", false),
    Row::alias("rtp_packets_jitter", "inbound_rtp_packets_jitter", true),
    Row::alias("rtcp_packets_received", "inbound_rtcp_packets", false),
    Row::alias("rtcp_packets_sent", "outbound_rtcp_packets", false),
    Row::alias("rtcp_packets_in_error", "inbound_rtcp_packets_in_error", false),
];
/// Rows of `rtmp_conns`, in MediaMTX's order.
const RTMP_CONNS: &[Row] = &[
    Row::new("", false, true),
    Row::new("inbound_bytes", false, false),
    Row::new("outbound_bytes", false, false),
    Row::new("outbound_frames_discarded", false, false),
];
/// Deprecated rows of `rtmp_conns`: aliases of the rows above.
const RTMP_CONNS_DEPRECATED: &[Row] =
    &[Row::alias("bytes_received", "inbound_bytes", false), Row::alias("bytes_sent", "outbound_bytes", false)];
/// Rows of `srt_conns`, in MediaMTX's order.
const SRT_CONNS: &[Row] = &[
    Row::new("", false, true),
    Row::new("packets_sent", false, false),
    Row::new("packets_received", false, false),
    Row::new("packets_sent_unique", false, false),
    Row::new("packets_received_unique", false, false),
    Row::new("packets_send_loss", false, false),
    Row::new("packets_received_loss", false, false),
    Row::new("packets_retrans", false, false),
    Row::new("packets_received_retrans", false, false),
    Row::new("packets_sent_ack", false, false),
    Row::new("packets_received_ack", false, false),
    Row::new("packets_sent_nak", false, false),
    Row::new("packets_received_nak", false, false),
    Row::new("packets_sent_km", false, false),
    Row::new("packets_received_km", false, false),
    Row::new("us_snd_duration", false, false),
    Row::new("packets_received_belated", false, false),
    Row::new("packets_send_drop", false, false),
    Row::new("packets_received_drop", false, false),
    Row::new("packets_received_undecrypt", false, false),
    Row::new("bytes_sent", false, false),
    Row::new("bytes_received", false, false),
    Row::new("bytes_sent_unique", false, false),
    Row::new("bytes_received_unique", false, false),
    Row::new("bytes_received_loss", false, false),
    Row::new("bytes_retrans", false, false),
    Row::new("bytes_received_retrans", false, false),
    Row::new("bytes_received_belated", false, false),
    Row::new("bytes_send_drop", false, false),
    Row::new("bytes_received_drop", false, false),
    Row::new("bytes_received_undecrypt", false, false),
    Row::new("us_packets_send_period", true, true),
    Row::new("packets_flow_window", false, true),
    Row::new("packets_flight_size", false, true),
    Row::new("ms_rtt", true, true),
    Row::new("mbps_send_rate", true, true),
    Row::new("mbps_receive_rate", true, true),
    Row::new("mbps_link_capacity", true, true),
    Row::new("bytes_avail_send_buf", false, true),
    Row::new("bytes_avail_receive_buf", false, true),
    Row::new("mbps_max_bw", true, true),
    Row::new("bytes_mss", false, true),
    Row::new("packets_send_buf", false, true),
    Row::new("bytes_send_buf", false, true),
    Row::new("ms_send_buf", false, true),
    Row::new("ms_send_tsb_pd_delay", false, true),
    Row::new("packets_receive_buf", false, true),
    Row::new("bytes_receive_buf", false, true),
    Row::new("ms_receive_buf", false, true),
    Row::new("ms_receive_tsb_pd_delay", false, true),
    Row::new("packets_reorder_tolerance", false, true),
    Row::new("packets_received_avg_belated_time", false, true),
    Row::new("packets_send_loss_rate", true, true),
    Row::new("packets_received_loss_rate", true, true),
    Row::new("outbound_frames_discarded", false, false),
];
/// Rows of `webrtc_sessions`, in MediaMTX's order.
const WEBRTC_SESSIONS: &[Row] = &[
    Row::new("", false, true),
    Row::new("inbound_bytes", false, false),
    Row::new("inbound_rtp_packets", false, false),
    Row::new("inbound_rtp_packets_lost", false, false),
    Row::new("inbound_rtp_packets_jitter", true, true),
    Row::new("inbound_rtcp_packets", false, false),
    Row::new("outbound_bytes", false, false),
    Row::new("outbound_rtp_packets", false, false),
    Row::new("outbound_rtcp_packets", false, false),
    Row::new("outbound_frames_discarded", false, false),
];
/// Deprecated rows of `webrtc_sessions`: aliases of the rows above.
const WEBRTC_SESSIONS_DEPRECATED: &[Row] = &[
    Row::alias("bytes_received", "inbound_bytes", false),
    Row::alias("bytes_sent", "outbound_bytes", false),
    Row::alias("rtp_packets_received", "inbound_rtp_packets", false),
    Row::alias("rtp_packets_sent", "outbound_rtp_packets", false),
    Row::alias("rtp_packets_lost", "inbound_rtp_packets_lost", false),
    Row::alias("rtp_packets_jitter", "inbound_rtp_packets_jitter", true),
    Row::alias("rtcp_packets_received", "inbound_rtcp_packets", false),
    Row::alias("rtcp_packets_sent", "outbound_rtcp_packets", false),
];
/// Rows of `moq_sessions`, in MediaMTX's order.
const MOQ_SESSIONS: &[Row] =
    &[Row::new("", false, true), Row::new("inbound_bytes", false, false), Row::new("outbound_bytes", false, false)];

macro_rules! def {
    ($section:ident, $prefix:literal, $title:literal, $notes:expr, $labels:expr, $rows:expr, $dep:expr) => {
        Def {
            section: Section::$section,
            prefix: $prefix,
            title: $title,
            notes: $notes,
            labels: $labels,
            rows: $rows,
            deprecated: $dep,
        }
    };
}

/// Every section after Paths and the forward destinations (which have
/// their own code), in MediaMTX's order.
pub(super) static DEFS: &[Def] = &[
    def!(
        HlsSession,
        "hls_sessions",
        "HLS sessions",
        REMOTE_NOTE,
        &[Label::Id, Label::Path, Label::Remote],
        HLS_SESSIONS,
        None
    ),
    def!(
        HlsMuxer,
        "hls_muxers",
        "HLS muxers",
        &[],
        &[Label::Name],
        HLS_MUXERS,
        Some(("HLS muxers (deprecated)", HLS_MUXERS_DEPRECATED))
    ),
    def!(
        RtspConn,
        "rtsp_conns",
        "RTSP connections",
        &[],
        &[Label::Id],
        RTSP_CONNS,
        Some(("RTSP connections (deprecated)", RTSP_CONNS_DEPRECATED))
    ),
    def!(
        RtspSession,
        "rtsp_sessions",
        "RTSP sessions",
        REMOTE_NOTE,
        SESSION,
        RTSP_SESSIONS,
        Some(("RTSP sessions (deprecated)", RTSP_SESSIONS_DEPRECATED))
    ),
    def!(
        RtspsConn,
        "rtsps_conns",
        "RTSPS connections",
        &[],
        &[Label::Id],
        RTSP_CONNS,
        Some(("RTSPS connections (deprecated)", RTSP_CONNS_DEPRECATED))
    ),
    def!(
        RtspsSession,
        "rtsps_sessions",
        "RTSPS sessions",
        REMOTE_NOTE,
        SESSION,
        RTSP_SESSIONS,
        Some(("RTSPS sessions (deprecated)", RTSP_SESSIONS_DEPRECATED))
    ),
    def!(
        RtmpConn,
        "rtmp_conns",
        "RTMP connections",
        REMOTE_NOTE,
        SESSION,
        RTMP_CONNS,
        Some(("RTMP connections (deprecated)", RTMP_CONNS_DEPRECATED))
    ),
    def!(
        RtmpsConn,
        "rtmps_conns",
        "RTMPS connections",
        REMOTE_NOTE,
        SESSION,
        RTMP_CONNS,
        Some(("RTMPS connections (deprecated)", RTMP_CONNS_DEPRECATED))
    ),
    def!(SrtConn, "srt_conns", "SRT connections", REMOTE_NOTE, SESSION, SRT_CONNS, None),
    def!(
        WebrtcSession,
        "webrtc_sessions",
        "WebRTC sessions",
        REMOTE_NOTE,
        SESSION,
        WEBRTC_SESSIONS,
        Some(("WebRTC sessions (deprecated)", WEBRTC_SESSIONS_DEPRECATED))
    ),
    def!(MoqSession, "moq_sessions", "MoQ sessions", REMOTE_NOTE, SESSION, MOQ_SESSIONS, None),
];
