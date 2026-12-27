//! The model of a multivariant ("master") playlist.

use crate::media::{Key, Quirks, Start};

/// `EXT-X-STREAM-INF` and the URI line after it: one way to see the stream.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Variant {
    /// The media playlist's URI as written.
    pub uri: String,
    /// `BANDWIDTH`: the peak, in bits a second (0 when the playlist forgot it).
    pub bandwidth: u64,
    /// `AVERAGE-BANDWIDTH`.
    pub average_bandwidth: Option<u64>,
    /// `CODECS` as written.
    pub codecs: Option<String>,
    /// `SUPPLEMENTAL-CODECS` as written.
    pub supplemental_codecs: Option<String>,
    /// `RESOLUTION`: width and height.
    pub resolution: Option<(u32, u32)>,
    /// `FRAME-RATE`, in thousandths of a frame a second.
    pub frame_rate_milli: Option<u32>,
    /// `VIDEO-RANGE` (`SDR`, `PQ`, `HLG`).
    pub video_range: Option<String>,
    /// `HDCP-LEVEL`.
    pub hdcp_level: Option<String>,
    /// `AUDIO`: the group of audio renditions.
    pub audio: Option<String>,
    /// `VIDEO`: the group of video renditions.
    pub video: Option<String>,
    /// `SUBTITLES`: the group of subtitle renditions.
    pub subtitles: Option<String>,
    /// `CLOSED-CAPTIONS`: a group, or `None` as the word (`Some(None)`).
    pub closed_captions: Option<Option<String>>,
}

impl Variant {
    /// The bandwidth a choice is made on: the average when the playlist says
    /// it, the peak otherwise.
    pub fn typical_bandwidth(&self) -> u64 {
        self.average_bandwidth.unwrap_or(self.bandwidth)
    }

    /// The same stream at another URI: every attribute equal (RFC 8216 6.3.4:
    /// such a variant is a backup of the first).
    pub fn same_stream_as(&self, other: &Self) -> bool {
        Self { uri: String::new(), ..self.clone() } == Self { uri: String::new(), ..other.clone() }
    }
}

/// `EXT-X-I-FRAME-STREAM-INF`: a keyframes-only playlist (listed, never chosen).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct IframeVariant {
    /// `URI`.
    pub uri: String,
    /// `BANDWIDTH`.
    pub bandwidth: u64,
    /// `AVERAGE-BANDWIDTH`.
    pub average_bandwidth: Option<u64>,
    /// `CODECS`.
    pub codecs: Option<String>,
    /// `RESOLUTION`.
    pub resolution: Option<(u32, u32)>,
    /// `VIDEO-RANGE`.
    pub video_range: Option<String>,
    /// `HDCP-LEVEL`.
    pub hdcp_level: Option<String>,
    /// `VIDEO`.
    pub video: Option<String>,
}

/// `TYPE` of an `EXT-X-MEDIA`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenditionType {
    /// A sound.
    Audio,
    /// A picture.
    Video,
    /// Subtitles.
    Subtitles,
    /// Closed captions carried in the video.
    ClosedCaptions,
}

/// `EXT-X-MEDIA`: an alternative rendition of a group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rendition {
    /// `TYPE`.
    pub kind: RenditionType,
    /// `GROUP-ID`.
    pub group_id: String,
    /// `NAME`.
    pub name: String,
    /// `LANGUAGE`.
    pub language: Option<String>,
    /// `ASSOC-LANGUAGE`.
    pub assoc_language: Option<String>,
    /// `DEFAULT=YES`.
    pub default: bool,
    /// `AUTOSELECT=YES`.
    pub autoselect: bool,
    /// `FORCED=YES`.
    pub forced: bool,
    /// `CHANNELS` as written (`2`, `6/JOC`).
    pub channels: Option<String>,
    /// `URI`: absent when the rendition is in the variant's own media.
    pub uri: Option<String>,
    /// `INSTREAM-ID`.
    pub instream_id: Option<String>,
    /// `CHARACTERISTICS`.
    pub characteristics: Option<String>,
}

/// `EXT-X-SESSION-DATA`, kept and not acted on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionData {
    /// `DATA-ID`.
    pub data_id: String,
    /// `VALUE`.
    pub value: Option<String>,
    /// `URI`.
    pub uri: Option<String>,
    /// `LANGUAGE`.
    pub language: Option<String>,
}

/// `EXT-X-CONTENT-STEERING`, kept and not acted on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentSteering {
    /// `SERVER-URI`.
    pub server_uri: String,
    /// `PATHWAY-ID`.
    pub pathway_id: Option<String>,
}

/// A multivariant playlist.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Master {
    /// `EXT-X-VERSION`.
    pub version: Option<u8>,
    /// `EXT-X-INDEPENDENT-SEGMENTS`.
    pub independent_segments: bool,
    /// `EXT-X-START`.
    pub start: Option<Start>,
    /// The variants, in the order written.
    pub variants: Vec<Variant>,
    /// The keyframe-only variants.
    pub iframe_variants: Vec<IframeVariant>,
    /// The renditions.
    pub renditions: Vec<Rendition>,
    /// `EXT-X-SESSION-DATA`.
    pub session_data: Vec<SessionData>,
    /// `EXT-X-SESSION-KEY`.
    pub session_keys: Vec<Key>,
    /// `EXT-X-CONTENT-STEERING`.
    pub content_steering: Option<ContentSteering>,
    /// The variables the master defined: what a media playlist may import.
    pub variables: Vec<(String, String)>,
    /// What was tolerated.
    pub quirks: Quirks,
    /// `EXT-X-STREAM-INF` tags that had no URI after them (dropped).
    pub variants_without_uri: u32,
}

impl Master {
    /// A master of one variant: the URI of a media playlist that was given
    /// where a master was expected.
    pub fn single(uri: &str) -> Self {
        Self { variants: vec![Variant { uri: uri.to_owned(), ..Variant::default() }], ..Self::default() }
    }
}
