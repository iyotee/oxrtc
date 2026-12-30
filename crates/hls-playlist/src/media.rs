//! The model of a media playlist: plain data, nothing here reads or writes.

use std::sync::Arc;

use crate::ll::{OpenSegment, Part, PreloadHint, RenditionReport, ServerControl, Skip};

/// `EXT-X-BYTERANGE`, with the offset resolved (an omitted offset is the byte
/// after the previous range of the same resource).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ByteRange {
    /// Number of bytes.
    pub length: u64,
    /// First byte.
    pub offset: u64,
}

/// How a segment is encrypted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyMethod {
    /// Not encrypted.
    None,
    /// AES-128 CBC over the whole segment.
    Aes128,
    /// Sample encryption (`cbcs`-style).
    SampleAes,
    /// Sample encryption, AES-CTR (`cenc`-style).
    SampleAesCtr,
    /// Any other method, as written (at most 32 bytes): the engine declines.
    Other(String),
}

/// `EXT-X-KEY`: in force for every segment after it until a key of the same
/// format replaces it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    /// The method.
    pub method: KeyMethod,
    /// Where the key is (absent for `NONE`).
    pub uri: Option<String>,
    /// The initialisation vector, left-padded with zeros to 16 bytes. Absent:
    /// the segment's media sequence number, as RFC 8216 5.2 says.
    pub iv: Option<[u8; 16]>,
    /// `KEYFORMAT`; absent means `identity`.
    pub key_format: Option<String>,
    /// `KEYFORMATVERSIONS`.
    pub key_format_versions: Option<String>,
}

impl Key {
    /// The key format, `identity` when none was written.
    pub fn format(&self) -> &str {
        self.key_format.as_deref().unwrap_or("identity")
    }
}

/// `EXT-X-MAP`: the initialisation section of the segments after it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Map {
    /// Where it is.
    pub uri: String,
    /// The part of the resource, when it is one.
    pub byte_range: Option<ByteRange>,
}

/// One media segment with everything in force at it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    /// The URI as written (relative references are resolved by the engine).
    pub uri: String,
    /// `EXTINF`, in whole microseconds.
    pub duration_us: u64,
    /// The text after the comma of `EXTINF`.
    pub title: String,
    /// The part of the resource, when it is one.
    pub byte_range: Option<ByteRange>,
    /// The `EXT-X-MAP` in force.
    pub map: Option<Arc<Map>>,
    /// The `EXT-X-KEY`s in force, one per key format, ordered by format.
    pub keys: Arc<[Key]>,
    /// `EXT-X-DISCONTINUITY` before this segment.
    pub discontinuity: bool,
    /// `EXT-X-PROGRAM-DATE-TIME`, as microseconds since the Unix epoch.
    pub program_date_time_us: Option<i64>,
    /// `EXT-X-GAP`: there is no media here.
    pub gap: bool,
    /// `EXT-X-BITRATE` in force, in kilobits a second.
    pub bitrate_kbps: Option<u64>,
    /// The duration, rounded, is above the target duration (RFC 8216 4.4.4.1
    /// forbids it; encoders write it anyway).
    pub over_target: bool,
    /// The `EXT-X-PART`s of this segment, when the playlist still lists them.
    pub parts: Vec<Part>,
}

/// `EXT-X-PLAYLIST-TYPE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaylistType {
    /// Never changes.
    Vod,
    /// Only grows.
    Event,
}

/// `EXT-X-START`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Start {
    /// `TIME-OFFSET` in microseconds (negative: from the end).
    pub time_offset_us: i64,
    /// `PRECISE=YES`.
    pub precise: bool,
}

/// One attribute of a date range that is not a defined one (`X-*` and
/// unknown names), as written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtraAttr {
    /// The name.
    pub name: String,
    /// The value without quotes.
    pub value: String,
    /// Whether it was a quoted string.
    pub quoted: bool,
}

/// `EXT-X-DATERANGE`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DateRange {
    /// `ID`.
    pub id: String,
    /// `CLASS`.
    pub class: Option<String>,
    /// `START-DATE` as written.
    pub start_date: String,
    /// `START-DATE` in microseconds since the epoch, when it parses.
    pub start_us: Option<i64>,
    /// `END-DATE` as written.
    pub end_date: Option<String>,
    /// `DURATION` in microseconds.
    pub duration_us: Option<u64>,
    /// `PLANNED-DURATION` in microseconds.
    pub planned_duration_us: Option<u64>,
    /// `CUE` as written.
    pub cue: Option<String>,
    /// `SCTE35-CMD`, as written (`0x...`).
    pub scte35_cmd: Option<String>,
    /// `SCTE35-OUT`.
    pub scte35_out: Option<String>,
    /// `SCTE35-IN`.
    pub scte35_in: Option<String>,
    /// `END-ON-NEXT=YES`.
    pub end_on_next: bool,
    /// Every other attribute, `X-*` included.
    pub extra: Vec<ExtraAttr>,
}

/// A vendor tag the engine may care about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkerKind {
    /// `EXT-X-TWITCH-PREFETCH`: the next segment, not yet complete.
    TwitchPrefetch,
    /// `EXT-X-CUE-OUT`: an ad break starts.
    CueOut,
    /// `EXT-X-CUE-OUT-CONT`: inside an ad break.
    CueOutCont,
    /// `EXT-X-CUE-IN`: the ad break ends.
    CueIn,
    /// `EXT-OATCLS-SCTE35`: a splice message.
    Scte35,
}

/// A vendor tag and where it stood.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Marker {
    /// Which tag.
    pub kind: MarkerKind,
    /// The index of the segment it stood before (the segment count when it
    /// stood after the last one).
    pub before_segment: usize,
    /// The tag's value as written, cut at 512 bytes.
    pub value: String,
}

/// What the playlist did that the specification does not allow and encoders do
/// anyway: each is read as the encoder meant it and reported here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Quirks {
    /// A byte order mark opened the file.
    pub bom: bool,
    /// Lines ended with CR LF.
    pub crlf: bool,
    /// Lines ended with a lone CR.
    pub cr_only: bool,
    /// The last line had no line break.
    pub no_final_newline: bool,
    /// No `EXT-X-VERSION`.
    pub no_version: bool,
    /// No `EXT-X-TARGETDURATION`.
    pub no_target_duration: bool,
    /// No `EXT-X-MEDIA-SEQUENCE` (it is 0, as RFC 8216 says).
    pub no_media_sequence: bool,
    /// `EXTINF` without a comma (the title is empty).
    pub extinf_without_comma: u32,
    /// `EXTINF` of 0 or a negative number (read as 0).
    pub zero_duration: u32,
    /// Segments whose rounded duration is above the target duration.
    pub over_target: u32,
    /// Segments whose duration is above 1.5 times the target duration.
    pub over_one_and_a_half: u32,
    /// A URI line with no `EXTINF` before it (ignored).
    pub stray_uris: u32,
    /// A `EXT-X-BYTERANGE` with no offset and no previous range (offset 0).
    pub orphan_byte_ranges: u32,
    /// An `EXT-X-PROGRAM-DATE-TIME` that is not a date (ignored).
    pub bad_dates: u32,
}

/// A media playlist.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Media {
    /// `EXT-X-VERSION`.
    pub version: Option<u8>,
    /// `EXT-X-TARGETDURATION`, in seconds.
    pub target_duration: Option<u64>,
    /// `EXT-X-MEDIA-SEQUENCE`: the number of the first segment (0 when absent).
    pub media_sequence: u64,
    /// `EXT-X-DISCONTINUITY-SEQUENCE` (0 when absent).
    pub discontinuity_sequence: u64,
    /// `EXT-X-PLAYLIST-TYPE`.
    pub playlist_type: Option<PlaylistType>,
    /// `EXT-X-ENDLIST`.
    pub endlist: bool,
    /// `EXT-X-INDEPENDENT-SEGMENTS`.
    pub independent_segments: bool,
    /// `EXT-X-I-FRAMES-ONLY`.
    pub iframes_only: bool,
    /// `EXT-X-START`.
    pub start: Option<Start>,
    /// The segments, in order.
    pub segments: Vec<Segment>,
    /// The segment being built, when parts of it are listed.
    pub open: Option<OpenSegment>,
    /// `EXT-X-PART-INF`: `PART-TARGET`, in microseconds.
    pub part_target_us: Option<u64>,
    /// `EXT-X-SERVER-CONTROL`.
    pub server_control: Option<ServerControl>,
    /// `EXT-X-PRELOAD-HINT`s.
    pub preload_hints: Vec<PreloadHint>,
    /// `EXT-X-RENDITION-REPORT`s.
    pub rendition_reports: Vec<RenditionReport>,
    /// `EXT-X-SKIP`: this is a delta update.
    pub skip: Option<Skip>,
    /// The date ranges.
    pub dateranges: Vec<DateRange>,
    /// The vendor tags.
    pub markers: Vec<Marker>,
    /// What was tolerated.
    pub quirks: Quirks,
}

impl Media {
    /// The media sequence number of segment `index` of those listed (a
    /// delta update's skipped segments come before them).
    pub fn sequence_of(&self, index: usize) -> u64 {
        self.media_sequence.saturating_add(self.skipped()).saturating_add(u64::try_from(index).unwrap_or(u64::MAX))
    }

    /// The segments a delta update left out (0 otherwise).
    pub fn skipped(&self) -> u64 {
        self.skip.as_ref().map_or(0, |s| s.segments)
    }

    /// The summed duration of the segments, in microseconds.
    pub fn duration_us(&self) -> u64 {
        self.segments.iter().fold(0u64, |sum, s| sum.saturating_add(s.duration_us))
    }
}
