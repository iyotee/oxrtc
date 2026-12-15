//! VP9 (VP9 Bitstream and Decoding Process Specification v0.6, section 6.2):
//! the uncompressed header of a frame, up to the picture size, which is enough
//! to tell a key frame from an inter frame, a shown frame from a hidden one,
//! and to write the stream's `vpcC` and codec string.
//!
//! What a header holds depends on the frame. A **key frame** carries the sync
//! code `49 83 42`, the colour configuration (bit depth, colour space, range,
//! subsampling) and the picture size, and refreshes all eight reference slots.
//! An **intra-only frame** (a hidden, non-key frame with `intra_only` set)
//! carries the sync code and a size, and the colour configuration only from
//! profile 1 up (profile 0 means 8-bit 4:2:0, BT.601). An **inter frame** names
//! three references and either spells its size or takes a reference's: that
//! size is known only to a reader that has seen the frames which set the
//! reference slots, so [`Header::size`] is `None` for it and [`Tracker`] fills
//! it in. A **`show_existing_frame`** header is one bit field and a slot number.
//!
//! The helpers: [`superframe`] splits a packet into frames (Annex B),
//! [`level`] estimates the level from the picture size and rate (Annex A), and
//! [`Config`] turns a key frame's facts into the core's parameters, the `vpcC`
//! box and the codec string.

use oxrtc_core::bits::BitReader;
use oxrtc_core::{CodecParams, ParamsError, Subsampling};

use crate::vpcc::{CHROMA_420_COLOCATED, VpcC};
use crate::webvideo::{VideoError, subsampling, subsampling_flags};

pub mod level;
pub mod superframe;
mod tracker;

pub use tracker::{Packet, Tracker};

/// The sync code every key frame and intra-only frame carries.
pub const SYNC_CODE: [u8; 3] = [0x49, 0x83, 0x42];

/// `color_space` 7: RGB.
pub const CS_RGB: u8 = 7;

/// `color_space` 1: BT.601, what an intra-only frame of profile 0 implies.
pub const CS_BT_601: u8 = 1;

/// The colour configuration of a frame (section 6.2.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColorConfig {
    /// 8, 10 or 12.
    pub bit_depth: u8,
    /// 0 unknown, 1 BT.601, 2 BT.709, 3 SMPTE 170, 4 SMPTE 240, 5 BT.2020, 7 RGB.
    pub color_space: u8,
    /// Whether the samples use the full range (always for RGB).
    pub full_range: bool,
    /// Horizontal chroma subsampling.
    pub subsampling_x: bool,
    /// Vertical chroma subsampling.
    pub subsampling_y: bool,
}

/// An uncompressed header, as far as this reader goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    /// The profile 0 to 3.
    pub profile: u8,
    /// The frame is a copy of a reference slot to show, with no data of its own.
    pub show_existing_frame: bool,
    /// Which slot, when `show_existing_frame`.
    pub frame_to_show_map_idx: u8,
    /// `frame_type` is `KEY_FRAME` (never for `show_existing_frame`).
    pub key_frame: bool,
    /// The frame is displayed (always, for `show_existing_frame`).
    pub show_frame: bool,
    /// `error_resilient_mode`.
    pub error_resilient_mode: bool,
    /// `intra_only`: a hidden frame that is not a key frame and predicts from nothing.
    pub intra_only: bool,
    /// Which of the eight slots the frame replaces (`0xFF` for a key frame, 0 for
    /// `show_existing_frame`).
    pub refresh_frame_flags: u8,
    /// Present on key frames and intra-only frames.
    pub color: Option<ColorConfig>,
    /// The picture size, present when the header spells it (and, from a
    /// [`Tracker`], when it names a slot whose size is known).
    pub size: Option<(u32, u32)>,
    /// For an inter frame that takes its size from a reference: the slot.
    pub size_from_slot: Option<u8>,
    /// `ref_frame_idx` of an inter frame (the slots of its three references).
    pub ref_frame_idx: Option<[u8; 3]>,
}

impl Header {
    /// A frame a decoder can start from: a key frame.
    pub fn is_key_frame(&self) -> bool {
        self.key_frame
    }

    /// Whether the frame produces a picture (a shown frame or a shown copy).
    pub fn is_shown(&self) -> bool {
        self.show_frame
    }

    /// The stream facts a key frame (or an intra-only frame) gives.
    pub fn config(&self) -> Option<Config> {
        let (color, (width, height)) = (self.color?, self.size?);
        Some(Config { profile: self.profile, color, width, height })
    }
}

/// What a decoder needs to be configured, from a key frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Config {
    /// The profile.
    pub profile: u8,
    /// The colour configuration.
    pub color: ColorConfig,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

impl Config {
    /// The chroma subsampling.
    pub fn subsampling(&self) -> Subsampling {
        subsampling(self.color.subsampling_x, self.color.subsampling_y)
    }

    /// The parameters of the core's VP9 variant.
    pub fn params(&self) -> Result<CodecParams, ParamsError> {
        CodecParams::vp9(self.profile, self.color.bit_depth, self.subsampling(), self.width, self.height)
    }

    /// The level (times ten) of this picture at `fps` pictures a second: see
    /// [`level::level_for`].
    pub fn level(&self, fps: u32) -> u8 {
        level::level_for(self.width, self.height, fps)
    }

    /// The `vpcC` of a `vp09` sample entry at `fps`. 4:4:0, which the box has no
    /// code for, is [`VideoError::Unsupported`].
    pub fn vpcc(&self, fps: u32) -> Result<VpcC, VideoError> {
        let code = match self.subsampling() {
            Subsampling::Yuv420 => CHROMA_420_COLOCATED,
            other => VpcC::chroma_code(other).ok_or(VideoError::Unsupported("VP9 4:4:0 has no vpcC chroma code"))?,
        };
        let (colour_primaries, transfer_characteristics, matrix_coefficients) =
            cicp(self.color.color_space, self.color.bit_depth);
        Ok(VpcC {
            profile: self.profile,
            level: self.level(fps),
            bit_depth: self.color.bit_depth,
            chroma_subsampling: code,
            full_range: self.color.full_range,
            colour_primaries,
            transfer_characteristics,
            matrix_coefficients,
        })
    }

    /// The short codec string, `vp09.PP.LL.DD`.
    pub fn codec_string(&self, fps: u32) -> String {
        format!("vp09.{:02}.{:02}.{:02}", self.profile, self.level(fps), self.color.bit_depth)
    }
}

/// The ITU-T H.273 codes (primaries, transfer, matrix) a VP9 `color_space`
/// stands for: 0 unknown is "unspecified" (2, 2, 2), 1 BT.601 (5, 6, 5), 2
/// BT.709 (1, 1, 1), 3 SMPTE 170 (6, 6, 6), 4 SMPTE 240 (7, 7, 7), 5 BT.2020 (9,
/// 14 or 15 by bit depth, 9) and 7 RGB (1, 13, 0).
pub fn cicp(color_space: u8, bit_depth: u8) -> (u8, u8, u8) {
    match color_space {
        1 => (5, 6, 5),
        2 => (1, 1, 1),
        3 => (6, 6, 6),
        4 => (7, 7, 7),
        5 => (9, if bit_depth >= 12 { 15 } else { 14 }, 9),
        CS_RGB => (1, 13, 0),
        _ => (2, 2, 2),
    }
}

fn color_config(r: &mut BitReader<'_>, profile: u8) -> Result<ColorConfig, VideoError> {
    let bit_depth = if profile >= 2 { if r.bit()? { 12 } else { 10 } } else { 8 };
    let color_space = r.u8(3)?;
    let odd = profile % 2 == 1;
    let (full_range, subsampling_x, subsampling_y);
    if color_space == CS_RGB {
        if !odd {
            return Err(VideoError::Invalid("VP9 RGB needs profile 1 or 3"));
        }
        (full_range, subsampling_x, subsampling_y) = (true, false, false);
        if r.bit()? {
            return Err(VideoError::Invalid("VP9 reserved bit set"));
        }
    } else {
        full_range = r.bit()?;
        if odd {
            (subsampling_x, subsampling_y) = (r.bit()?, r.bit()?);
            if subsampling_x && subsampling_y {
                return Err(VideoError::Invalid("VP9 profile 1 or 3 with 4:2:0"));
            }
            if r.bit()? {
                return Err(VideoError::Invalid("VP9 reserved bit set"));
            }
        } else {
            (subsampling_x, subsampling_y) = (true, true);
        }
    }
    Ok(ColorConfig { bit_depth, color_space, full_range, subsampling_x, subsampling_y })
}

fn sync_code(r: &mut BitReader<'_>) -> Result<(), VideoError> {
    let code = [r.u8(8)?, r.u8(8)?, r.u8(8)?];
    if code == SYNC_CODE { Ok(()) } else { Err(VideoError::Invalid("VP9 frame without its sync code")) }
}

fn frame_size(r: &mut BitReader<'_>) -> Result<(u32, u32), VideoError> {
    let width = r.bits(16)? as u32 + 1;
    let height = r.bits(16)? as u32 + 1;
    Ok((width, height))
}

/// Reads the uncompressed header of the frame at the start of `data` (one frame:
/// split a superframe with [`superframe::split`] first).
pub fn parse_header(data: &[u8]) -> Result<Header, VideoError> {
    let mut r = BitReader::new(data);
    if r.bits(2)? != 2 {
        return Err(VideoError::Invalid("VP9 frame marker is not 2"));
    }
    let low = u8::from(r.bit()?);
    let profile = (u8::from(r.bit()?) << 1) | low;
    if profile == 3 && r.bit()? {
        return Err(VideoError::Unsupported("VP9 profile above 3"));
    }
    let mut h = Header {
        profile,
        show_existing_frame: false,
        frame_to_show_map_idx: 0,
        key_frame: false,
        show_frame: true,
        error_resilient_mode: false,
        intra_only: false,
        refresh_frame_flags: 0,
        color: None,
        size: None,
        size_from_slot: None,
        ref_frame_idx: None,
    };
    if r.bit()? {
        h.show_existing_frame = true;
        h.frame_to_show_map_idx = r.u8(3)?;
        return Ok(h);
    }
    h.key_frame = !r.bit()?;
    h.show_frame = r.bit()?;
    h.error_resilient_mode = r.bit()?;
    if h.key_frame {
        sync_code(&mut r)?;
        h.color = Some(color_config(&mut r, profile)?);
        h.size = Some(frame_size(&mut r)?);
        h.refresh_frame_flags = 0xFF;
        return Ok(h);
    }
    h.intra_only = if h.show_frame { false } else { r.bit()? };
    if !h.error_resilient_mode {
        r.skip(2)?; // reset_frame_context
    }
    if h.intra_only {
        sync_code(&mut r)?;
        h.color = Some(if profile > 0 {
            color_config(&mut r, profile)?
        } else {
            let (subsampling_x, subsampling_y) = subsampling_flags(Subsampling::Yuv420);
            ColorConfig { bit_depth: 8, color_space: CS_BT_601, full_range: false, subsampling_x, subsampling_y }
        });
        h.refresh_frame_flags = r.u8(8)?;
        h.size = Some(frame_size(&mut r)?);
        return Ok(h);
    }
    h.refresh_frame_flags = r.u8(8)?;
    let mut refs = [0u8; 3];
    for slot in &mut refs {
        *slot = r.u8(3)?;
        r.skip(1)?; // ref_frame_sign_bias
    }
    h.ref_frame_idx = Some(refs);
    for slot in refs {
        if r.bit()? {
            h.size_from_slot = Some(slot); // found_ref
            return Ok(h);
        }
    }
    h.size = Some(frame_size(&mut r)?);
    Ok(h)
}

#[cfg(test)]
mod tests;
