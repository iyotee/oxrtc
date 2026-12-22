//! The `CODECS` attribute (RFC 6381 strings) read into families, and the one
//! table that says which of them oxrtc carries from an HLS source.

use oxrtc_core::Codec;

use crate::text;

/// The most entries of one `CODECS` list read.
pub const MAX_CODEC_ENTRIES: usize = 16;
/// The longest entry kept as text.
pub const MAX_CODEC_TEXT: usize = 64;

/// A codec family, as far as a playlist names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Family {
    /// `avc1`, `avc2`, `avc3`, `avc4`: H.264.
    Avc {
        /// `(profile_idc, constraint flags, level_idc)` when the string gives them.
        profile_level: Option<(u8, u8, u8)>,
    },
    /// `hvc1`, `hev1`: H.265 (the in-band flavour is `hev1`).
    Hevc {
        /// `hev1`: the parameter sets travel in the media.
        in_band: bool,
    },
    /// `dvh1`, `dvhe`: Dolby Vision on an HEVC base layer.
    DolbyVision {
        /// `dvhe`: in-band parameter sets.
        in_band: bool,
    },
    /// `av01`.
    Av1,
    /// `vp09` (or `vp9`).
    Vp9,
    /// `vp08`.
    Vp8,
    /// `mp4a.40.N`: MPEG-4 audio, N the audio object type (2 AAC-LC, 5 HE-AAC, 29 HE-AACv2).
    Aac {
        /// The audio object type.
        object_type: u8,
    },
    /// MPEG-1/2 audio layers (`mp4a.40.34`, `mp4a.6B`, `mp4a.69`, `mp3`).
    MpegAudio,
    /// `ac-3` or `mp4a.A5`.
    Ac3,
    /// `ec-3` or `mp4a.A6`.
    Eac3,
    /// `opus`.
    Opus,
    /// `flac` (`fLaC`).
    Flac,
    /// `wvtt`: WebVTT in MP4.
    WebVtt,
    /// `stpp`: TTML in MP4.
    Stpp,
    /// `id3`: timed metadata.
    Id3,
    /// Anything else (the first entry word, at most 16 bytes).
    Unknown(String),
}

/// What a family is made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    /// Pictures.
    Video,
    /// Sound.
    Audio,
    /// Subtitles.
    Text,
    /// Timed metadata.
    Data,
    /// Not known.
    Unknown,
}

impl Family {
    /// Video, audio, text, data or not known.
    pub const fn class(&self) -> Class {
        match self {
            Self::Avc { .. } | Self::Hevc { .. } | Self::DolbyVision { .. } | Self::Av1 | Self::Vp9 | Self::Vp8 => {
                Class::Video
            }
            Self::Aac { .. } | Self::MpegAudio | Self::Ac3 | Self::Eac3 | Self::Opus | Self::Flac => Class::Audio,
            Self::WebVtt | Self::Stpp => Class::Text,
            Self::Id3 => Class::Data,
            Self::Unknown(_) => Class::Unknown,
        }
    }
}

/// One entry of a `CODECS` list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodecEntry {
    /// The entry as written, cut at 64 bytes.
    pub text: String,
    /// What it names.
    pub family: Family,
}

/// The entries of a `CODECS` value (at most [`MAX_CODEC_ENTRIES`]).
pub fn parse_codecs(list: &str) -> Vec<CodecEntry> {
    list.split(',')
        .map(text::trim)
        .filter(|e| !e.is_empty())
        .take(MAX_CODEC_ENTRIES)
        .map(|entry| CodecEntry { text: crate::media_parse::cut(entry, MAX_CODEC_TEXT), family: family_of(entry) })
        .collect()
}

fn hex_pair(s: &str, at: usize) -> Option<u8> {
    u8::from_str_radix(s.get(at..at + 2)?, 16).ok()
}

/// The family one entry names.
pub fn family_of(entry: &str) -> Family {
    let (head, tail) = entry.split_once('.').unwrap_or((entry, ""));
    let lower = head.to_ascii_lowercase();
    match lower.as_str() {
        "avc1" | "avc2" | "avc3" | "avc4" => {
            let profile_level =
                (tail.len() == 6).then(|| Some((hex_pair(tail, 0)?, hex_pair(tail, 2)?, hex_pair(tail, 4)?))).flatten();
            Family::Avc { profile_level }
        }
        "hvc1" => Family::Hevc { in_band: false },
        "hev1" => Family::Hevc { in_band: true },
        "dvh1" => Family::DolbyVision { in_band: false },
        "dvhe" => Family::DolbyVision { in_band: true },
        "av01" => Family::Av1,
        "vp09" | "vp9" => Family::Vp9,
        "vp08" | "vp8" => Family::Vp8,
        "mp4a" => mp4a(tail),
        "mp3" => Family::MpegAudio,
        "ac-3" => Family::Ac3,
        "ec-3" => Family::Eac3,
        "opus" => Family::Opus,
        "flac" => Family::Flac,
        "wvtt" => Family::WebVtt,
        "stpp" => Family::Stpp,
        "id3" => Family::Id3,
        _ => Family::Unknown(crate::media_parse::cut(head, 16)),
    }
}

/// `mp4a.<object type indication>[.<audio object type>]`.
fn mp4a(tail: &str) -> Family {
    let (oti, aot) = tail.split_once('.').unwrap_or((tail, ""));
    match oti.to_ascii_uppercase().as_str() {
        // A bare `mp4a` is read as AAC-LC, what every writer that omits it meant.
        "" => Family::Aac { object_type: 2 },
        "40" => match text::uint(aot) {
            Some(34) => Family::MpegAudio,
            Some(n) => Family::Aac { object_type: u8::try_from(n).unwrap_or(u8::MAX) },
            None => Family::Aac { object_type: 2 },
        },
        "69" | "6B" => Family::MpegAudio,
        "A5" => Family::Ac3,
        "A6" => Family::Eac3,
        _ => Family::Unknown("mp4a".to_owned()),
    }
}

/// Whether oxrtc carries a family.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Support {
    /// Carried as this core codec.
    Supported(Codec),
    /// Not carried, and why (the wording of a log line).
    Unsupported(&'static str),
}

/// The one table of what an HLS source carries. AV1, VP9, AC-3, E-AC-3 and
/// MP3 are `Unsupported` until the codec lane (F30) flips each entry here, and
/// `hls-media`'s own table (`unsupported.rs`) says the same of the segments.
pub fn codec_support(family: &Family) -> Support {
    match family {
        Family::Avc { .. } => Support::Supported(Codec::H264),
        Family::Hevc { .. } | Family::DolbyVision { .. } => Support::Supported(Codec::H265),
        Family::Aac { object_type: 2 | 5 | 29 } => Support::Supported(Codec::Aac),
        Family::Aac { .. } => Support::Unsupported("unsupported AAC audio object type"),
        Family::Opus => Support::Supported(Codec::Opus),
        Family::Flac => Support::Supported(Codec::Flac),
        Family::Av1 => Support::Unsupported("unsupported codec AV1"),
        Family::Vp9 => Support::Unsupported("unsupported codec VP9"),
        Family::Vp8 => Support::Unsupported("unsupported codec VP8"),
        Family::MpegAudio => Support::Unsupported("unsupported codec MPEG-1/2 audio"),
        Family::Ac3 => Support::Unsupported("unsupported codec AC-3"),
        Family::Eac3 => Support::Unsupported("unsupported codec E-AC-3"),
        Family::WebVtt | Family::Stpp => Support::Unsupported("subtitles are not carried"),
        Family::Id3 => Support::Unsupported("timed metadata is not carried"),
        Family::Unknown(_) => Support::Unsupported("unsupported codec"),
    }
}

/// The wording of a log line when no variant has a codec oxrtc carries.
pub const NO_SUPPORTED_CODEC: &str = "the stream doesn't contain any supported codec";
