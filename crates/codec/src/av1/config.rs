//! The `av1C` box of "AV1 Codec ISO Media File Format Binding" (v1.2), the
//! RFC 6381 codec string, and the core's parameters, built from a sequence
//! header.
//!
//! `av1C` is four bytes and the sequence header OBU (with its size field) as
//! `configOBUs`. The four bytes: the marker bit and version 1 (`0x81`);
//! `seq_profile` (3 bits) and `seq_level_idx_0` (5); `seq_tier_0`,
//! `high_bitdepth`, `twelve_bit`, `monochrome`, `chroma_subsampling_x`,
//! `chroma_subsampling_y` (one bit each) and `chroma_sample_position` (2); and
//! three reserved bits, the `initial_presentation_delay_present` bit and four
//! bits that are the delay minus one when it is present (the builder writes none).

use bytes::Bytes;
use oxrtc_core::{CodecParams, ParamsError};

use super::sequence::SequenceHeader;
use crate::webvideo::VideoError;

/// The fixed part of an `av1C`: four bytes.
const FIXED_LEN: usize = 4;

/// The facts an `av1C` holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Av1c {
    /// `seq_profile`.
    pub seq_profile: u8,
    /// `seq_level_idx_0`.
    pub seq_level_idx_0: u8,
    /// `seq_tier_0`.
    pub seq_tier_0: bool,
    /// `high_bitdepth`.
    pub high_bitdepth: bool,
    /// `twelve_bit`.
    pub twelve_bit: bool,
    /// `monochrome`.
    pub monochrome: bool,
    /// `chroma_subsampling_x`.
    pub chroma_subsampling_x: bool,
    /// `chroma_subsampling_y`.
    pub chroma_subsampling_y: bool,
    /// `chroma_sample_position`.
    pub chroma_sample_position: u8,
    /// `initial_presentation_delay_minus_one` when the box carries one.
    pub initial_presentation_delay_minus_one: Option<u8>,
    /// The `configOBUs`: the sequence header OBU, with its size field.
    pub config_obus: Vec<u8>,
}

impl Av1c {
    /// The payload of the box: the four bytes, then the OBUs.
    pub fn payload(&self) -> Vec<u8> {
        let delay = self.initial_presentation_delay_minus_one;
        let mut out = vec![
            0x81,
            ((self.seq_profile & 0x07) << 5) | (self.seq_level_idx_0 & 0x1F),
            (u8::from(self.seq_tier_0) << 7)
                | (u8::from(self.high_bitdepth) << 6)
                | (u8::from(self.twelve_bit) << 5)
                | (u8::from(self.monochrome) << 4)
                | (u8::from(self.chroma_subsampling_x) << 3)
                | (u8::from(self.chroma_subsampling_y) << 2)
                | (self.chroma_sample_position & 0x03),
            delay.map_or(0, |d| 0x10 | (d & 0x0F)),
        ];
        out.extend_from_slice(&self.config_obus);
        out
    }

    /// The whole box: its size, `av1C` and the payload.
    pub fn to_box(&self) -> Vec<u8> {
        let payload = self.payload();
        let mut out = Vec::with_capacity(8 + payload.len());
        out.extend_from_slice(&u32::try_from(8 + payload.len()).unwrap_or(u32::MAX).to_be_bytes());
        out.extend_from_slice(b"av1C");
        out.extend_from_slice(&payload);
        out
    }

    /// Reads a payload (without the box header): the marker and version must be
    /// `0x81` and the reserved bits zero.
    pub fn parse_payload(payload: &[u8]) -> Result<Self, VideoError> {
        let Some(&[b0, b1, b2, b3]) = payload.get(..FIXED_LEN) else {
            return Err(VideoError::Truncated);
        };
        if b0 != 0x81 {
            return Err(VideoError::Unsupported("av1C is not marker 1 version 1"));
        }
        if b3 & 0xE0 != 0 {
            return Err(VideoError::Invalid("av1C reserved bits are not zero"));
        }
        Ok(Self {
            seq_profile: b1 >> 5,
            seq_level_idx_0: b1 & 0x1F,
            seq_tier_0: b2 & 0x80 != 0,
            high_bitdepth: b2 & 0x40 != 0,
            twelve_bit: b2 & 0x20 != 0,
            monochrome: b2 & 0x10 != 0,
            chroma_subsampling_x: b2 & 0x08 != 0,
            chroma_subsampling_y: b2 & 0x04 != 0,
            chroma_sample_position: b2 & 0x03,
            initial_presentation_delay_minus_one: (b3 & 0x10 != 0).then_some(b3 & 0x0F),
            config_obus: payload.get(FIXED_LEN..).unwrap_or_default().to_vec(),
        })
    }
}

impl SequenceHeader {
    /// The `av1C` of this header; `sequence_obu` is the header's OBU with a size
    /// field (what [`super::UnitInfo::sequence`] carries).
    pub fn av1c(&self, sequence_obu: &[u8]) -> Av1c {
        Av1c {
            seq_profile: self.profile,
            seq_level_idx_0: self.level_idx,
            seq_tier_0: self.tier_high,
            high_bitdepth: self.color.high_bitdepth,
            twelve_bit: self.color.twelve_bit,
            monochrome: self.color.mono_chrome,
            chroma_subsampling_x: self.color.subsampling_x,
            chroma_subsampling_y: self.color.subsampling_y,
            chroma_sample_position: self.color.chroma_sample_position,
            initial_presentation_delay_minus_one: None,
            config_obus: sequence_obu.to_vec(),
        }
    }

    /// The RFC 6381 codec string `av01.P.LLT.DD`: the profile, the level index
    /// in two digits, the tier (`M` main, `H` high) and the bit depth in two
    /// digits.
    pub fn codec_string(&self) -> String {
        format!(
            "av01.{}.{:02}{}.{:02}",
            self.profile,
            self.level_idx,
            if self.tier_high { 'H' } else { 'M' },
            self.color.bit_depth
        )
    }
}

/// The core's parameters for a stream with this sequence header OBU (with a size
/// field, as [`super::UnitInfo::sequence`] carries it).
pub fn params(sequence_obu: &[u8]) -> Result<CodecParams, ParamsError> {
    CodecParams::av1(Bytes::copy_from_slice(sequence_obu))
}
