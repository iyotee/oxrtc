//! MediaMTX's runtime path, as `GET /v3/paths/list` and `/v3/paths/get/<name>`
//! write it (`internal/defs/api_path.go`, `api_path_track.go`,
//! `api_path_track_codec_props.go` of 1.21.3) and `GET /api/paths` writes it
//! here (N-PATHS-REGEX PA1).
//!
//! The notation is MediaMTX's camelCase on purpose: it is the notation of the
//! file's `paths:` too, and a client written for MediaMTX reads these keys.
//! The rest of oxrtc's API stays snake_case. Every key is always present, as
//! Go's encoder writes a struct without `omitempty`: a missing time is `null`,
//! a path with no track has `[]`, a codec with no properties has `null`. The
//! deprecated keys (`ready`, `readyTime`, `tracks`, `bytesReceived`,
//! `bytesSent`) are kept: clients written for MediaMTX still read them.
//!
//! `crates/api/tests/paths_api.rs` reads the goldens recorded from MediaMTX
//! 1.21.3 (`scripts/paths_golden_diff.py record`) into these types and writes
//! them back: a key, a type or a null that differs fails there.

use serde::{Deserialize, Serialize};

/// One path (`APIPath`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PathItem {
    /// The name of the stream.
    pub name: String,
    /// The entry of the file the name resolves to (the name itself for a plain
    /// entry, the pattern for a dynamic one).
    pub conf_name: String,
    /// Deprecated twin of `available`.
    pub ready: bool,
    /// Deprecated twin of `available_time`.
    pub ready_time: Option<String>,
    /// A source delivers tracks now.
    pub available: bool,
    /// When it began to (RFC 3339), `null` while it does not or when this
    /// server does not date it.
    pub available_time: Option<String>,
    /// A source is attached: configured and expected, or a publisher holding
    /// the path. A path can be online and not available (an on-demand source
    /// nobody reads yet).
    pub online: bool,
    /// When it became (RFC 3339), `null` while it is not or when this server
    /// does not date it.
    pub online_time: Option<String>,
    /// The source, `null` while the path has none.
    pub source: Option<PathSource>,
    /// Deprecated: the codec labels of `tracks2`.
    pub tracks: Vec<String>,
    /// The tracks a reader gets.
    pub tracks2: Vec<PathTrack>,
    /// Who reads the path now, by type and id, in that order.
    pub readers: Vec<PathReader>,
    /// Bytes the source delivered (0 while not available).
    pub inbound_bytes: u64,
    /// Bytes written to the readers (0 while not available).
    pub outbound_bytes: u64,
    /// Frames the source sent that could not be used.
    pub inbound_frames_in_error: u64,
    /// Deprecated twin of `inbound_bytes`.
    pub bytes_received: u64,
    /// Deprecated twin of `outbound_bytes`.
    pub bytes_sent: u64,
}

/// A path's source (`APIPathSource`): `rtspSource`, `rtspSession`, `rtmpConn`
/// and the other words of MediaMTX where it has the thing, `<scheme>Source`
/// for a source only oxrtc has (`ffmpegSource`, `onvifSource`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathSource {
    /// The kind of source.
    #[serde(rename = "type")]
    pub kind: String,
    /// A session's id (a UUID); empty for a source the file configures.
    pub id: String,
}

/// A reader of a path (`APIPathReader`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathReader {
    /// The kind of reader: `rtspSession`, `webRTCSession`, `hlsSession`...
    #[serde(rename = "type")]
    pub kind: String,
    /// Its id (a UUID).
    pub id: String,
}

/// One track (`APIPathTrack`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PathTrack {
    /// MediaMTX's label of the codec (`H264`, `MPEG-4 Audio`, `M-JPEG`).
    pub codec: String,
    /// What the codec carries, `null` for a codec MediaMTX shows nothing of.
    pub codec_props: Option<CodecProps>,
}

/// A codec's properties (`APIPathTrackCodecProps*`), by the keys they carry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum CodecProps {
    /// AV1.
    Av1(Av1Props),
    /// VP9.
    Vp9(Vp9Props),
    /// H.264 and H.265.
    Video(VideoProps),
    /// Opus.
    Opus(OpusProps),
    /// MPEG-4 Audio and AC-3.
    Audio(AudioProps),
    /// G.711.
    G711(G711Props),
    /// Linear PCM.
    Lpcm(LpcmProps),
}

/// `APIPathTrackCodecPropsAV1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Av1Props {
    /// Picture width (MediaMTX never fills it: 0).
    pub width: u32,
    /// Picture height (MediaMTX never fills it: 0).
    pub height: u32,
    /// `seq_profile`.
    pub profile: u32,
    /// `seq_level_idx`.
    pub level: u32,
    /// `seq_tier`.
    pub tier: u32,
}

/// `APIPathTrackCodecPropsVP9`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Vp9Props {
    /// The profile, 0 to 3.
    pub profile: u32,
}

/// `APIPathTrackCodecPropsH264` and `...H265`: the same four keys.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VideoProps {
    /// Picture width.
    pub width: u32,
    /// Picture height.
    pub height: u32,
    /// `Baseline`, `Main`, `High`... or the number.
    pub profile: String,
    /// `3`, `3.1`, `4.1`...
    pub level: String,
}

/// `APIPathTrackCodecPropsOpus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OpusProps {
    /// Channels.
    pub channel_count: u32,
}

/// `APIPathTrackCodecPropsMPEG4Audio` and `...AC3`: the same two keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AudioProps {
    /// Samples a second.
    pub sample_rate: u32,
    /// Channels.
    pub channel_count: u32,
}

/// `APIPathTrackCodecPropsG711`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct G711Props {
    /// mu-law (PCMU) rather than A-law (PCMA).
    pub mu_law: bool,
    /// Samples a second.
    pub sample_rate: u32,
    /// Channels.
    pub channel_count: u32,
}

/// `APIPathTrackCodecPropsLPCM`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LpcmProps {
    /// Bits a sample.
    pub bit_depth: u32,
    /// Samples a second.
    pub sample_rate: u32,
    /// Channels.
    pub channel_count: u32,
}

/// A page of paths (`APIPathList`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PathList {
    /// Paths in all, not in this page.
    pub item_count: usize,
    /// Pages of the asked size (0 when there is no path).
    pub page_count: usize,
    /// This page.
    pub items: Vec<PathItem>,
}
