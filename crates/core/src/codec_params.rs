//! Out-of-band codec configuration: what a source announces beside the frames
//! (parameter sets, a sequence header, a sample rate), one variant per codec
//! that needs any.
//!
//! The fields are public so that a parser can build one in a line, but a value
//! that came from the network goes through its constructor ([`CodecParams::vp9`]
//! and the others), which refuses nonsense with a [`ParamsError`] instead of
//! letting a later stage meet a profile of 7 or an empty sequence header.
//! [`CodecParams::validate`] runs the same checks on a value built by hand.
//!
//! | variant | codec | fields |
//! |---|---|---|
//! | `H264`, `H265`, `Aac` | the codec of the name | parameter sets, `AudioSpecificConfig` |
//! | `Vp8` | [`Codec::Vp8`] | the picture size (the key frame header's) |
//! | `Vp9` | [`Codec::Vp9`] | profile, bit depth, chroma subsampling, size: what `vpcC` and the RTP `profile-id` say |
//! | `Av1` | [`Codec::Av1`] | the sequence header OBU as `av1C`'s `configOBUs` carries it, header byte included |
//! | `Mpeg4Video` | [`Codec::Mpeg4Video`] | VOS, VO and VOL, start codes included: MP4's `DecoderSpecificInfo` |
//! | `Mpeg12Video` | [`Codec::Mpeg12Video`] | the sequence header with its start code, and whether it is MPEG-2 |
//! | `G726` | [`Codec::G726`] | bits per sample (2 to 5), and the packing of the samples |
//! | `MpegAudio` | [`Codec::MpegAudio`] | layer (1 to 3), MPEG-1 or MPEG-2 (LSF), sample rate |
//! | `Ac3` | [`Codec::Ac3`] | the fields of `dac3` |
//! | `Eac3` | [`Codec::Eac3`] | the `dec3` box payload |
//! | `Flac` | [`Codec::Flac`] | the 34 bytes of STREAMINFO |
//! | `Pass` | the three pass-through codecs | the `rtpmap` encoding name, the `fmtp` line, the payload type, verbatim |

use bytes::Bytes;
use thiserror::Error;

use crate::media::Codec;

/// The largest picture dimension any codec here can declare (VP9's 16 bits plus one).
pub const MAX_DIMENSION: u32 = 65_536;
/// The longest configuration blob a source may announce (a VOL header, a sequence header).
pub const MAX_CONFIG_BYTES: usize = 1024;
/// The longest `rtpmap` encoding name a pass-through track keeps.
pub const MAX_PASS_ENCODING: usize = 64;
/// The longest `fmtp` line a pass-through track keeps.
pub const MAX_PASS_FMTP: usize = 1024;

/// A parameter set that makes no sense.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ParamsError {
    /// A number outside the range its field allows.
    #[error("{field} is {value}, outside {min}..={max}")]
    OutOfRange {
        /// The field.
        field: &'static str,
        /// What was given.
        value: u64,
        /// Lowest allowed.
        min: u64,
        /// Highest allowed.
        max: u64,
    },
    /// A blob with nothing in it.
    #[error("{field} is empty")]
    Empty {
        /// The field.
        field: &'static str,
    },
    /// A blob longer than the bound.
    #[error("{field} is {len} bytes, more than {max}")]
    TooLong {
        /// The field.
        field: &'static str,
        /// Its length.
        len: usize,
        /// The bound.
        max: usize,
    },
    /// Anything else that does not hold together.
    #[error("{field}: {why}")]
    Invalid {
        /// The field.
        field: &'static str,
        /// What is wrong.
        why: &'static str,
    },
}

/// The chroma subsampling of a VP9 stream (`subsampling_x`, `subsampling_y`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Subsampling {
    /// 4:2:0.
    Yuv420,
    /// 4:2:2.
    Yuv422,
    /// 4:4:0.
    Yuv440,
    /// 4:4:4.
    Yuv444,
}

/// How the samples of a G.726 stream are packed into bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum G726Packing {
    /// RFC 3551's `G726-32` and the others: the first sample in the low bits,
    /// the packing FFmpeg calls little endian (`g726le`).
    Rfc3551,
    /// ITU-T I.366.2's AAL2 packing, the first sample in the high bits: what
    /// FFmpeg's RTP muxer writes as `AAL2-G726-32` for `g726`.
    Aal2,
}

/// Out-of-band codec configuration, when the source announced it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum CodecParams {
    /// Nothing announced (or nothing needed).
    #[default]
    None,
    /// H.264 parameter sets, without start codes or length prefixes.
    H264 {
        /// Sequence parameter set.
        sps: Bytes,
        /// Picture parameter set.
        pps: Bytes,
    },
    /// H.265 parameter sets, without start codes or length prefixes.
    H265 {
        /// Video parameter set.
        vps: Bytes,
        /// Sequence parameter set.
        sps: Bytes,
        /// Picture parameter set.
        pps: Bytes,
    },
    /// AAC `AudioSpecificConfig`.
    Aac {
        /// The raw config bytes.
        config: Bytes,
    },
    /// VP8: the picture size.
    Vp8 {
        /// Width in pixels.
        width: u32,
        /// Height in pixels.
        height: u32,
    },
    /// VP9.
    Vp9 {
        /// Profile 0 to 3.
        profile: u8,
        /// 8, 10 or 12.
        bit_depth: u8,
        /// Chroma subsampling.
        subsampling: Subsampling,
        /// Width in pixels.
        width: u32,
        /// Height in pixels.
        height: u32,
    },
    /// AV1: the sequence header OBU, with its header byte, as `av1C` carries it.
    Av1 {
        /// The OBU.
        sequence_header: Bytes,
    },
    /// MPEG-4 Part 2: VOS, VO and VOL with their start codes.
    Mpeg4Video {
        /// The configuration.
        config: Bytes,
    },
    /// MPEG-1 or MPEG-2 video.
    Mpeg12Video {
        /// The sequence header, start code `00 00 01 B3` included.
        sequence_header: Bytes,
        /// Whether the stream is MPEG-2 (a sequence extension follows).
        mpeg2: bool,
    },
    /// G.726.
    G726 {
        /// Bits per sample: 2, 3, 4 or 5 (16, 24, 32 and 40 kbit/s).
        bits: u8,
        /// How the samples are packed.
        packing: G726Packing,
    },
    /// MPEG-1/2 audio.
    MpegAudio {
        /// Layer 1 to 3.
        layer: u8,
        /// MPEG-2 (low sampling frequencies, 2.5 included) rather than MPEG-1.
        mpeg2: bool,
        /// Sample rate in Hz.
        sample_rate: u32,
    },
    /// AC-3, the fields of `dac3` (ETSI TS 102 366 annex F).
    Ac3 {
        /// Sample rate code, 0 to 2.
        fscod: u8,
        /// Bit stream identification, 0 to 8.
        bsid: u8,
        /// Bit stream mode, 0 to 7.
        bsmod: u8,
        /// Audio coding mode, 0 to 7.
        acmod: u8,
        /// Whether a low-frequency channel is present.
        lfeon: bool,
        /// Bit rate code, 0 to 18.
        bit_rate_code: u8,
    },
    /// E-AC-3, the payload of the `dec3` box.
    Eac3 {
        /// The box payload: `data_rate`, `num_ind_sub` and the substream entries.
        dec3: Bytes,
    },
    /// FLAC.
    Flac {
        /// The STREAMINFO block (34 bytes), without its metadata block header.
        streaminfo: [u8; 34],
    },
    /// Media of an encoding no table names, kept as the source declared it. The
    /// clock rate and channel count are the track's own ([`crate::TrackInfo`]).
    Pass {
        /// The `rtpmap` encoding name, as sent.
        encoding: String,
        /// The `fmtp` parameters, as sent (empty when there were none).
        fmtp: String,
        /// The RTP payload type the source used.
        payload_type: u8,
    },
}

impl CodecParams {
    /// VP8 of this size.
    pub fn vp8(width: u32, height: u32) -> Result<Self, ParamsError> {
        Self::checked(Self::Vp8 { width, height })
    }

    /// VP9: profile 0 is 8-bit 4:2:0, 1 is 8-bit anything else, 2 is 10 or 12-bit
    /// 4:2:0, 3 is 10 or 12-bit anything else.
    pub fn vp9(
        profile: u8,
        bit_depth: u8,
        subsampling: Subsampling,
        width: u32,
        height: u32,
    ) -> Result<Self, ParamsError> {
        Self::checked(Self::Vp9 { profile, bit_depth, subsampling, width, height })
    }

    /// AV1 with this sequence header OBU.
    pub fn av1(sequence_header: Bytes) -> Result<Self, ParamsError> {
        Self::checked(Self::Av1 { sequence_header })
    }

    /// MPEG-4 Part 2 with this VOS, VO and VOL.
    pub fn mpeg4_video(config: Bytes) -> Result<Self, ParamsError> {
        Self::checked(Self::Mpeg4Video { config })
    }

    /// MPEG-1 or MPEG-2 video with this sequence header.
    pub fn mpeg12_video(sequence_header: Bytes, mpeg2: bool) -> Result<Self, ParamsError> {
        Self::checked(Self::Mpeg12Video { sequence_header, mpeg2 })
    }

    /// G.726 at this many bits per sample.
    pub fn g726(bits: u8, packing: G726Packing) -> Result<Self, ParamsError> {
        Self::checked(Self::G726 { bits, packing })
    }

    /// MPEG audio of this layer and sample rate.
    pub fn mpeg_audio(layer: u8, mpeg2: bool, sample_rate: u32) -> Result<Self, ParamsError> {
        Self::checked(Self::MpegAudio { layer, mpeg2, sample_rate })
    }

    /// AC-3 with the fields of `dac3`.
    pub fn ac3(fscod: u8, bsid: u8, bsmod: u8, acmod: u8, lfeon: bool, bit_rate_code: u8) -> Result<Self, ParamsError> {
        Self::checked(Self::Ac3 { fscod, bsid, bsmod, acmod, lfeon, bit_rate_code })
    }

    /// E-AC-3 with this `dec3` payload.
    pub fn eac3(dec3: Bytes) -> Result<Self, ParamsError> {
        Self::checked(Self::Eac3 { dec3 })
    }

    /// FLAC with this STREAMINFO.
    pub fn flac(streaminfo: [u8; 34]) -> Result<Self, ParamsError> {
        Self::checked(Self::Flac { streaminfo })
    }

    /// Pass-through of this encoding, as the source declared it.
    pub fn pass(encoding: &str, fmtp: &str, payload_type: u8) -> Result<Self, ParamsError> {
        Self::checked(Self::Pass { encoding: encoding.to_owned(), fmtp: fmtp.to_owned(), payload_type })
    }

    fn checked(params: Self) -> Result<Self, ParamsError> {
        params.validate()?;
        Ok(params)
    }

    /// Whether these parameters are the ones of `codec` ([`CodecParams::None`]
    /// fits every codec: nothing was announced).
    pub fn fits(&self, codec: Codec) -> bool {
        match self {
            Self::None => true,
            Self::H264 { .. } => codec == Codec::H264,
            Self::H265 { .. } => codec == Codec::H265,
            Self::Aac { .. } => codec == Codec::Aac,
            Self::Vp8 { .. } => codec == Codec::Vp8,
            Self::Vp9 { .. } => codec == Codec::Vp9,
            Self::Av1 { .. } => codec == Codec::Av1,
            Self::Mpeg4Video { .. } => codec == Codec::Mpeg4Video,
            Self::Mpeg12Video { .. } => codec == Codec::Mpeg12Video,
            Self::G726 { .. } => codec == Codec::G726,
            Self::MpegAudio { .. } => codec == Codec::MpegAudio,
            Self::Ac3 { .. } => codec == Codec::Ac3,
            Self::Eac3 { .. } => codec == Codec::Eac3,
            Self::Flac { .. } => codec == Codec::Flac,
            Self::Pass { .. } => codec.is_pass_through(),
        }
    }
}

#[cfg(test)]
#[path = "codec_params_tests.rs"]
mod tests;
