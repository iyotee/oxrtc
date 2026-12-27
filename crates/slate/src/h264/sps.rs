//! The fields a slate needs from a camera's sequence parameter set
//! (ITU-T H.264, 7.3.2.1.1), read with the core's bounded bit reader.
//!
//! A camera's SPS is hostile input: every read is checked, the picture size is
//! bounded before it is believed, and the scaling lists (which are skipped, not
//! kept) are bounded by their syntax. What cannot be made into a slate falls
//! back to [`SpsInfo::default_for`] the default size, never to a guess.

use oxrtc_core::bits::{BitReader, Exhausted, rbsp};

use crate::canvas::{MAX_HEIGHT, MAX_WIDTH, MIN_SIDE};

/// Most entries of the picture order count cycle (H.264 bounds it at 255).
const MAX_POC_CYCLE: u32 = 255;

/// Profiles a slate can speak: it uses only what Baseline has (CAVLC, intra
/// pictures, skipped P macroblocks, one slice, frames), which every one of
/// them allows. High 4:4:4 Predictive (244) and High 4:2:2 (122) are accepted
/// at 4:2:0 and 8 bits; the intra-only and multi-view profiles are not.
const SLATE_PROFILES: [u8; 7] = [66, 77, 88, 100, 110, 122, 244];

/// Profiles whose SPS carries the chroma format and the bit depths.
fn has_chroma_fields(profile: u8) -> bool {
    matches!(profile, 100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135)
}

/// What the writer takes from a camera's SPS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpsInfo {
    /// `profile_idc`.
    pub profile: u8,
    /// The constraint flags and the two reserved bits, as one byte.
    pub constraints: u8,
    /// `level_idc`.
    pub level: u8,
    /// `seq_parameter_set_id`.
    pub id: u8,
    /// `chroma_format_idc` (1 for 4:2:0).
    pub chroma_format: u8,
    /// Luma bit depth.
    pub bit_depth_luma: u8,
    /// Chroma bit depth.
    pub bit_depth_chroma: u8,
    /// `log2_max_frame_num_minus4 + 4`.
    pub log2_max_frame_num: u8,
    /// `pic_order_cnt_type`.
    pub poc_type: u8,
    /// `max_num_ref_frames`.
    pub max_num_ref_frames: u32,
    /// `frame_mbs_only_flag`.
    pub frame_mbs_only: bool,
    /// Whether the SPS carries a scaling matrix.
    pub scaling_matrix: bool,
    /// The coded width, in macroblocks.
    pub width_mbs: u32,
    /// The coded height, in macroblocks (frame units).
    pub height_mbs: u32,
    /// The visible width, after cropping, in pixels.
    pub width: u32,
    /// The visible height, after cropping, in pixels.
    pub height: u32,
}

/// Why an SPS was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SpsError {
    /// Not an SPS NAL unit, or it ends before the picture size.
    #[error("not a readable H.264 SPS")]
    Unreadable,
    /// A picture order count cycle over 255, or a size that does not fit.
    #[error("an SPS field out of range")]
    OutOfRange,
}

impl From<Exhausted> for SpsError {
    fn from(_: Exhausted) -> Self {
        SpsError::Unreadable
    }
}

impl SpsInfo {
    /// Reads an SPS NAL unit, header byte included.
    pub fn parse(nal: &[u8]) -> Result<Self, SpsError> {
        if nal.first().map(|b| b & 0x1f) != Some(7) {
            return Err(SpsError::Unreadable);
        }
        let data = rbsp(nal.get(1..).unwrap_or_default());
        let mut r = BitReader::new(&data);
        let profile = r.u8(8)?;
        let constraints = r.u8(8)?;
        let level = r.u8(8)?;
        let id = u8::try_from(r.ue()?).map_err(|_| SpsError::OutOfRange)?;
        let (mut chroma_format, mut depth_luma, mut depth_chroma, mut scaling_matrix) = (1u32, 8u32, 8u32, false);
        if has_chroma_fields(profile) {
            chroma_format = r.ue()?;
            if chroma_format == 3 {
                r.bit()?; // separate_colour_plane_flag
            }
            depth_luma = r.ue()?.saturating_add(8);
            depth_chroma = r.ue()?.saturating_add(8);
            r.bit()?; // qpprime_y_zero_transform_bypass_flag
            scaling_matrix = r.bit()?;
            if scaling_matrix {
                for i in 0..(if chroma_format == 3 { 12 } else { 8 }) {
                    if r.bit()? {
                        skip_scaling_list(&mut r, if i < 6 { 16 } else { 64 })?;
                    }
                }
            }
        }
        let log2_max_frame_num = r.ue()?.saturating_add(4);
        let poc_type = r.ue()?;
        match poc_type {
            0 => {
                r.ue()?; // log2_max_pic_order_cnt_lsb_minus4
            }
            1 => {
                r.bit()?; // delta_pic_order_always_zero_flag
                r.se()?;
                r.se()?;
                let cycle = r.ue()?;
                if cycle > MAX_POC_CYCLE {
                    return Err(SpsError::OutOfRange);
                }
                for _ in 0..cycle {
                    r.se()?;
                }
            }
            _ => {}
        }
        let max_num_ref_frames = r.ue()?;
        r.bit()?; // gaps_in_frame_num_value_allowed_flag
        let width_mbs = u64::from(r.ue()?) + 1;
        let height_units = u64::from(r.ue()?) + 1;
        let frame_mbs_only = r.bit()?;
        if !frame_mbs_only {
            r.bit()?; // mb_adaptive_frame_field_flag
        }
        r.bit()?; // direct_8x8_inference_flag
        let mut crop = [0u64; 4];
        if r.bit()? {
            for side in &mut crop {
                *side = u64::from(r.ue()?);
            }
        }
        let [left, right, top, bottom] = crop;
        let field_factor = if frame_mbs_only { 1 } else { 2 };
        let (crop_x, crop_y) = match chroma_format {
            0 | 3 => (1, field_factor),
            2 => (2, field_factor),
            _ => (2, 2 * field_factor),
        };
        let height_mbs = height_units * field_factor;
        let width = (width_mbs * 16).checked_sub(crop_x * (left + right));
        let height = (height_mbs * 16).checked_sub(crop_y * (top + bottom));
        let fit = |v: Option<u64>| v.and_then(|v| u32::try_from(v).ok()).filter(|&v| v > 0);
        let (Some(width), Some(height)) = (fit(width), fit(height)) else {
            return Err(SpsError::OutOfRange);
        };
        let narrow = |v: u32| u8::try_from(v).map_err(|_| SpsError::OutOfRange);
        Ok(Self {
            profile,
            constraints,
            level,
            id,
            chroma_format: narrow(chroma_format)?,
            bit_depth_luma: narrow(depth_luma)?,
            bit_depth_chroma: narrow(depth_chroma)?,
            log2_max_frame_num: narrow(log2_max_frame_num)?,
            poc_type: narrow(poc_type)?,
            max_num_ref_frames,
            frame_mbs_only,
            scaling_matrix,
            width_mbs: u32::try_from(width_mbs).map_err(|_| SpsError::OutOfRange)?,
            height_mbs: u32::try_from(height_mbs).map_err(|_| SpsError::OutOfRange)?,
            width,
            height,
        })
    }

    /// Whether a slate can be made at this SPS's profile and size: a profile
    /// of [`SLATE_PROFILES`], 4:2:0 at 8 bits, frame coding, a visible size of
    /// even sides within the canvas bounds. The level, the cropping, the
    /// scaling lists, the order count and the reference count are not asked:
    /// the slate writes its own.
    pub fn usable(&self) -> bool {
        let side = |v: u32, min: usize, max: usize| usize::try_from(v).is_ok_and(|v| (min..=max).contains(&v));
        SLATE_PROFILES.contains(&self.profile)
            && self.chroma_format == 1
            && self.bit_depth_luma == 8
            && self.bit_depth_chroma == 8
            && self.frame_mbs_only
            && self.width.is_multiple_of(2)
            && self.height.is_multiple_of(2)
            && side(self.width, MIN_SIDE, MAX_WIDTH)
            && side(self.height, MIN_SIDE, MAX_HEIGHT)
    }

    /// The SPS a slate has when the camera's cannot be used: Constrained
    /// Baseline at `width` x `height`, the level the size needs.
    pub fn default_for(width: u32, height: u32) -> Self {
        let (width_mbs, height_mbs) = (width.div_ceil(16), height.div_ceil(16));
        Self {
            profile: 66,
            constraints: 0xC0,
            level: 0,
            id: 0,
            chroma_format: 1,
            bit_depth_luma: 8,
            bit_depth_chroma: 8,
            log2_max_frame_num: 8,
            poc_type: 2,
            max_num_ref_frames: 1,
            frame_mbs_only: true,
            scaling_matrix: false,
            width_mbs,
            height_mbs,
            width,
            height,
        }
    }
}

fn skip_scaling_list(r: &mut BitReader<'_>, size: usize) -> Result<(), Exhausted> {
    let (mut last, mut next) = (8i64, 8i64);
    for _ in 0..size {
        if next != 0 {
            next = (last + r.se()?).rem_euclid(256);
        }
        if next != 0 {
            last = next;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::h264::params::Params;

    /// A High profile 1280x720 SPS as x264 writes it (a real encode).
    const X264_720P: [u8; 31] = [
        0x67, 0x64, 0x00, 0x1f, 0xac, 0xd9, 0x40, 0x50, 0x05, 0xbb, 0x01, 0x6a, 0x02, 0x02, 0x02, 0x80, 0x00, 0x00,
        0x03, 0x00, 0x80, 0x00, 0x00, 0x19, 0x07, 0x8c, 0x18, 0xcb, 0x00, 0x00, 0x00,
    ];

    #[test]
    fn an_x264_sps_is_read_as_the_encoder_wrote_it() {
        let info = SpsInfo::parse(&X264_720P).unwrap();
        assert_eq!((info.profile, info.level, info.width, info.height), (100, 31, 1280, 720));
        assert_eq!((info.chroma_format, info.bit_depth_luma, info.frame_mbs_only), (1, 8, true));
        assert!(info.usable());
    }

    #[test]
    fn the_slates_own_sets_read_the_same_through_this_reader_and_the_mp4_crate() {
        for (w, h) in [(16, 16), (176, 144), (330, 202), (1280, 720), (1920, 1080), (3840, 2160), (8192, 4320)] {
            for camera in [None, Some(X264_720P.as_slice())] {
                let params = Params::after_camera(camera, (w, h));
                let (sps, pps) = (params.sps_nal(), params.pps_nal());
                let info = SpsInfo::parse(&sps).unwrap();
                assert_eq!(
                    (info.width, info.height, info.profile, info.level),
                    (params.width, params.height, params.profile, params.level)
                );
                assert_eq!((info.poc_type, info.max_num_ref_frames, info.id), (2, 1, params.sps_id));
                let track = oxrtc_core::TrackInfo::video(oxrtc_core::Codec::H264)
                    .with_params(oxrtc_core::CodecParams::H264 { sps: sps.into(), pps: pps.into() });
                assert_eq!(oxrtc_mp4::picture_size(&track), Some((params.width, params.height)));
                let string = oxrtc_mp4::codec_string(&track).unwrap();
                assert_eq!(
                    string,
                    format!("avc1.{:02x}{:02x}{:02x}", params.profile, params.constraints, params.level)
                );
            }
        }
    }

    #[test]
    fn the_camera_keeps_its_profile_its_level_and_its_size_and_the_slate_takes_other_ids() {
        let params = Params::after_camera(Some(&X264_720P), (640, 360));
        assert_eq!((params.profile, params.level, params.width, params.height), (100, 31, 1280, 720));
        assert_eq!(params.sps_id, 1);
        assert_eq!(params.constraints & 0x10, 0, "never the intra-only flag");
    }

    #[test]
    fn no_prefix_of_a_real_sps_panics_and_most_are_refused() {
        let mut refused = 0;
        for end in 0..X264_720P.len() {
            if SpsInfo::parse(&X264_720P[..end]).is_err() {
                refused += 1;
            }
        }
        assert!(refused >= 8, "{refused}");
    }

    #[test]
    fn what_cannot_be_a_slate_falls_back_to_the_configured_size() {
        // High 4:4:4 intra (44) is intra-only; field coding, 4:2:2 and 10 bits are not made.
        let mut info = SpsInfo::parse(&X264_720P).unwrap();
        for change in [
            |i: &mut SpsInfo| i.profile = 44,
            |i: &mut SpsInfo| i.profile = 83,
            |i: &mut SpsInfo| i.frame_mbs_only = false,
            |i: &mut SpsInfo| i.chroma_format = 2,
            |i: &mut SpsInfo| i.bit_depth_luma = 10,
            |i: &mut SpsInfo| i.width = 8194,
            |i: &mut SpsInfo| i.height = 15,
            |i: &mut SpsInfo| i.width = 1281,
        ] {
            let before = info;
            change(&mut info);
            assert!(!info.usable(), "{info:?}");
            info = before;
        }
        assert!(SpsInfo::parse(&[0x68, 1, 2, 3]).is_err(), "a PPS is not an SPS");
        // An SPS whose cropping is larger than its picture is refused, never a size of 0 or a wrap.
        let mut w = crate::h264::bitwriter::BitWriter::new();
        w.bits(66, 8);
        w.bits(0, 8);
        w.bits(30, 8);
        w.ue(0);
        w.ue(0);
        w.ue(2);
        w.ue(1);
        w.bit(false);
        w.ue(0);
        w.ue(0);
        w.bit(true);
        w.bit(true);
        w.bit(true);
        for side in [0, 9, 0, 0] {
            w.ue(side);
        }
        let mut nal = vec![0x67];
        nal.extend(w.finish());
        assert_eq!(SpsInfo::parse(&nal), Err(SpsError::OutOfRange));
    }
}
