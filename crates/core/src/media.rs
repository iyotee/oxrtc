//! Media vocabulary: kinds, codecs and track descriptions. The out-of-band facts
//! a codec needs are [`CodecParams`] (`codec_params.rs`, re-exported here).
//!
//! Every codec oxrtc will ever name is declared here (F30 CDC1), so that no
//! lane that adds a protocol edits this enum again: each lane writes table rows
//! for the codecs it carries. Naming a codec is not carrying it: a crate that
//! does not carry one lists it as unsupported, with the reason, in its own table.
//!
//! # The clock contract
//!
//! [`TrackInfo::clock_rate`] is the unit of [`crate::Frame::pts`] and of the RTP
//! timestamps a reader is given. [`Codec::clock_rule`] says what it must be, and
//! [`TrackInfo::validate`] checks it:
//!
//! | codec | clock | the sound's sample rate |
//! |---|---|---|
//! | video (every codec) and [`Codec::Klv`] | 90000 | none |
//! | [`Codec::Opus`] | 48000 | 48000 |
//! | [`Codec::G722`] | 8000 (RFC 3551: a historical error kept for ever) | 16000 |
//! | [`Codec::G726`] | 8000 | 8000 |
//! | [`Codec::MpegAudio`] | 90000 (RFC 2250's, not the sample rate) | in the params |
//! | AAC, G.711, L8, L16, L24, AC-3, E-AC-3, FLAC | the sample rate | the clock |
//! | `Pass*` | what the source declared | none |

pub use crate::codec_params::{CodecParams, G726Packing, ParamsError, Subsampling};

/// What a track carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MediaKind {
    /// Pictures.
    Video,
    /// Sound.
    Audio,
    /// Timed metadata: KLV, and what a source sends that is neither picture nor
    /// sound. Never part of [`MediaKind::ALL`]: only a consumer that asks for it
    /// sees one.
    Data,
}

impl MediaKind {
    /// The picture and the sound, video first: the order tracks are listed in.
    /// A data track is not in it: no egress that does not ask for data may meet one.
    pub const ALL: [MediaKind; 2] = [MediaKind::Video, MediaKind::Audio];

    /// Every kind, data last: for the code that does handle data tracks.
    pub const WITH_DATA: [MediaKind; 3] = [MediaKind::Video, MediaKind::Audio, MediaKind::Data];

    /// Lower-case name, as used in queries and SDP (`video`, `audio`, `data`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Video => "video",
            Self::Audio => "audio",
            Self::Data => "data",
        }
    }
}

/// How a codec's RTP clock rate is decided (see the module's clock contract).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClockRule {
    /// Always this rate.
    Fixed(u32),
    /// The sound's sample rate, whatever the source declared.
    SampleRate,
    /// Whatever the source declared (pass-through).
    Declared,
}

/// A codec oxrtc can name. Carrying is not decoding: the core never looks
/// inside a frame beyond the length prefixes of NAL-based codecs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Codec {
    /// H.264 / AVC.
    H264,
    /// H.265 / HEVC.
    H265,
    /// Motion JPEG.
    Jpeg,
    /// Opus.
    Opus,
    /// G.711 A-law.
    Pcma,
    /// G.711 mu-law.
    Pcmu,
    /// AAC (MPEG-4 audio).
    Aac,
    /// Linear 16-bit PCM, big endian.
    L16,
    /// VP8.
    Vp8,
    /// VP9.
    Vp9,
    /// AV1.
    Av1,
    /// MPEG-4 Part 2 video (RTP `MP4V-ES`, ISO 14496-2).
    Mpeg4Video,
    /// MPEG-1 and MPEG-2 video (RTP `MPV`): one variant, the params say which,
    /// as MPEG-TS, RTP and MediaMTX's format treat them as one.
    Mpeg12Video,
    /// G.722 (16 kHz wideband; its RTP clock is 8000).
    G722,
    /// G.726 ADPCM at 16, 24, 32 or 40 kbit/s.
    G726,
    /// MPEG-1 and MPEG-2 audio, layers I to III (RTP `MPA`; MP3 is layer III).
    MpegAudio,
    /// AC-3 (Dolby Digital).
    Ac3,
    /// E-AC-3 (Dolby Digital Plus).
    Eac3,
    /// FLAC.
    Flac,
    /// Linear 8-bit PCM, unsigned.
    L8,
    /// Linear 24-bit PCM, big endian.
    L24,
    /// SMPTE ST 336 KLV metadata (kind [`MediaKind::Data`]).
    Klv,
    /// Video of an encoding no row names, relayed packet for packet (CDC7).
    PassVideo,
    /// Sound of an encoding no row names, relayed packet for packet (CDC7).
    PassAudio,
    /// Metadata of an encoding no row names, relayed packet for packet (CDC7).
    PassData,
}

impl Codec {
    /// Every codec, in declaration order. Each crate's ratchet test loops over it.
    pub const ALL: [Codec; 25] = [
        Codec::H264,
        Codec::H265,
        Codec::Jpeg,
        Codec::Opus,
        Codec::Pcma,
        Codec::Pcmu,
        Codec::Aac,
        Codec::L16,
        Codec::Vp8,
        Codec::Vp9,
        Codec::Av1,
        Codec::Mpeg4Video,
        Codec::Mpeg12Video,
        Codec::G722,
        Codec::G726,
        Codec::MpegAudio,
        Codec::Ac3,
        Codec::Eac3,
        Codec::Flac,
        Codec::L8,
        Codec::L24,
        Codec::Klv,
        Codec::PassVideo,
        Codec::PassAudio,
        Codec::PassData,
    ];

    /// The kind of track this codec belongs to.
    pub fn kind(self) -> MediaKind {
        match self {
            Self::H264
            | Self::H265
            | Self::Jpeg
            | Self::Vp8
            | Self::Vp9
            | Self::Av1
            | Self::Mpeg4Video
            | Self::Mpeg12Video
            | Self::PassVideo => MediaKind::Video,
            Self::Opus
            | Self::Pcma
            | Self::Pcmu
            | Self::Aac
            | Self::L16
            | Self::G722
            | Self::G726
            | Self::MpegAudio
            | Self::Ac3
            | Self::Eac3
            | Self::Flac
            | Self::L8
            | Self::L24
            | Self::PassAudio => MediaKind::Audio,
            Self::Klv | Self::PassData => MediaKind::Data,
        }
    }

    /// Canonical lower-case name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::H264 => "h264",
            Self::H265 => "h265",
            Self::Jpeg => "jpeg",
            Self::Opus => "opus",
            Self::Pcma => "pcma",
            Self::Pcmu => "pcmu",
            Self::Aac => "aac",
            Self::L16 => "l16",
            Self::Vp8 => "vp8",
            Self::Vp9 => "vp9",
            Self::Av1 => "av1",
            Self::Mpeg4Video => "mpeg4v",
            Self::Mpeg12Video => "mpeg12v",
            Self::G722 => "g722",
            Self::G726 => "g726",
            Self::MpegAudio => "mpa",
            Self::Ac3 => "ac3",
            Self::Eac3 => "eac3",
            Self::Flac => "flac",
            Self::L8 => "l8",
            Self::L24 => "l24",
            Self::Klv => "klv",
            Self::PassVideo => "pass-video",
            Self::PassAudio => "pass-audio",
            Self::PassData => "pass-data",
        }
    }

    /// Parses a codec name, accepting the usual aliases (`hevc`, `alaw`,
    /// `mjpeg`, `mp3`, `ac-3`, `smpte336m`...). Case-insensitive; anything
    /// longer than 16 bytes is refused without being looked at.
    pub fn parse(name: &str) -> Option<Self> {
        if name.len() > 16 {
            return None;
        }
        let codec = match name.to_ascii_lowercase().as_str() {
            "h264" | "avc" => Self::H264,
            "h265" | "hevc" => Self::H265,
            "jpeg" | "mjpeg" => Self::Jpeg,
            "opus" => Self::Opus,
            "pcma" | "alaw" => Self::Pcma,
            "pcmu" | "mulaw" | "ulaw" => Self::Pcmu,
            "aac" | "mpeg4-generic" => Self::Aac,
            "l16" | "pcm" => Self::L16,
            "vp8" => Self::Vp8,
            "vp9" => Self::Vp9,
            "av1" => Self::Av1,
            "mpeg4v" | "mp4v" | "mp4v-es" | "mpeg4" => Self::Mpeg4Video,
            "mpeg12v" | "mpeg2" | "mpeg1" | "mpv" | "mpeg2video" | "mpeg1video" => Self::Mpeg12Video,
            "g722" | "g.722" => Self::G722,
            "g726" | "g.726" => Self::G726,
            "mpa" | "mp3" | "mp2" | "mp1" | "mpeg-audio" => Self::MpegAudio,
            "ac3" | "ac-3" => Self::Ac3,
            "eac3" | "ec3" | "e-ac-3" | "ec-3" => Self::Eac3,
            "flac" => Self::Flac,
            "l8" | "pcm8" | "u8" => Self::L8,
            "l24" | "pcm24" => Self::L24,
            "klv" | "smpte336m" => Self::Klv,
            "pass-video" => Self::PassVideo,
            "pass-audio" => Self::PassAudio,
            "pass-data" => Self::PassData,
            _ => return None,
        };
        Some(codec)
    }

    /// Whether frames of this codec are length-prefixed NAL units.
    pub fn is_nal_based(self) -> bool {
        matches!(self, Self::H264 | Self::H265)
    }

    /// Whether this is one of the pass-through names (CDC7): media relayed as
    /// the source sent it, understood by no egress but RTSP's.
    pub fn is_pass_through(self) -> bool {
        matches!(self, Self::PassVideo | Self::PassAudio | Self::PassData)
    }

    /// How the RTP clock rate of a track of this codec is decided.
    pub fn clock_rule(self) -> ClockRule {
        match self {
            Self::H264
            | Self::H265
            | Self::Jpeg
            | Self::Vp8
            | Self::Vp9
            | Self::Av1
            | Self::Mpeg4Video
            | Self::Mpeg12Video
            | Self::Klv
            | Self::MpegAudio => ClockRule::Fixed(90_000),
            Self::Opus => ClockRule::Fixed(48_000),
            Self::G722 | Self::G726 => ClockRule::Fixed(8_000),
            Self::Pcma
            | Self::Pcmu
            | Self::Aac
            | Self::L16
            | Self::Ac3
            | Self::Eac3
            | Self::Flac
            | Self::L8
            | Self::L24 => ClockRule::SampleRate,
            Self::PassVideo | Self::PassAudio | Self::PassData => ClockRule::Declared,
        }
    }
}

/// One track of a source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackInfo {
    /// Video, audio or data.
    pub kind: MediaKind,
    /// Its codec.
    pub codec: Codec,
    /// RTP clock rate, in Hz: the unit of [`crate::Frame::pts`].
    pub clock_rate: u32,
    /// Audio channels (1 for video and data).
    pub channels: u16,
    /// Codec configuration, if known.
    pub params: CodecParams,
}

impl TrackInfo {
    /// A video track at the standard 90 kHz clock.
    pub fn video(codec: Codec) -> Self {
        Self { kind: MediaKind::Video, codec, clock_rate: 90_000, channels: 1, params: CodecParams::None }
    }

    /// An audio track.
    pub fn audio(codec: Codec, clock_rate: u32, channels: u16) -> Self {
        Self { kind: MediaKind::Audio, codec, clock_rate, channels, params: CodecParams::None }
    }

    /// A data track at the 90 kHz clock the pictures use, so that a metadata
    /// unit lines up with the picture it describes.
    pub fn data(codec: Codec) -> Self {
        Self { kind: MediaKind::Data, codec, clock_rate: 90_000, channels: 1, params: CodecParams::None }
    }

    /// The same track with its codec configuration.
    pub fn with_params(mut self, params: CodecParams) -> Self {
        self.params = params;
        self
    }

    /// The sample rate of a sound, which is not always the clock: G.722's clock
    /// is half of it and MPEG audio's is 90 kHz (the params carry the rate).
    /// `None` for pictures and data, and for MPEG audio announced without params.
    pub fn sample_rate(&self) -> Option<u32> {
        if self.kind != MediaKind::Audio {
            return None;
        }
        match self.codec {
            Codec::G722 => self.clock_rate.checked_mul(2),
            Codec::MpegAudio => match self.params {
                CodecParams::MpegAudio { sample_rate, .. } => Some(sample_rate),
                _ => None,
            },
            _ => Some(self.clock_rate),
        }
    }

    /// Whether the track agrees with itself: the kind is the codec's, the clock
    /// follows [`Codec::clock_rule`], a sound has channels, and the params are
    /// the codec's own and well formed.
    pub fn validate(&self) -> Result<(), ParamsError> {
        if self.kind != self.codec.kind() {
            return Err(ParamsError::Invalid { field: "kind", why: "not the kind of the codec" });
        }
        if self.clock_rate == 0 {
            return Err(ParamsError::Invalid { field: "clock_rate", why: "zero" });
        }
        if let ClockRule::Fixed(rate) = self.codec.clock_rule()
            && self.clock_rate != rate
        {
            return Err(ParamsError::Invalid { field: "clock_rate", why: "not the clock the codec runs at" });
        }
        if self.kind == MediaKind::Audio && self.channels == 0 {
            return Err(ParamsError::Invalid { field: "channels", why: "a sound with no channel" });
        }
        self.params.validate()?;
        if !self.params.fits(self.codec) {
            return Err(ParamsError::Invalid { field: "params", why: "not the parameters of the codec" });
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "media_tests.rs"]
mod tests;
