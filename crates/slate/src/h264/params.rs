//! The sequence and picture parameter sets of a slate (ITU-T H.264, 7.3.2.1.1
//! and 7.3.2.2), written from what [`SpsInfo`] read of the camera's SPS.
//!
//! The slate keeps what a player negotiates on (profile, constraint flags,
//! level, visible size) and writes the rest itself, so that every picture it
//! sends is decodable from these two sets alone:
//!
//! - frame coding, 4:2:0, 8 bits, no scaling matrix (flat), one reference frame;
//! - picture order count type 2 (output order is decoding order), and a VUI
//!   that says so (`max_num_reorder_frames` 0, `max_dec_frame_buffering` 1) and
//!   that the colours are BT.709 limited range, as the canvas draws them;
//! - CAVLC, deblocking switched off, and a quantiser chosen so that one DC
//!   level is exactly one step of the sample value (see `picture.rs`).
//!
//! The parameter set ids differ from the camera's, so a decoder that keeps the
//! camera's sets does not have them replaced by the slate's.

use super::bitwriter::{BitWriter, nal_unit};
use super::sps::SpsInfo;

/// `log2_max_frame_num`: frame numbers wrap at 256.
pub const LOG2_MAX_FRAME_NUM: u32 = 8;

/// The slice quantiser: at QP 28 an Intra16x16 luma DC level of `n` changes
/// every sample by exactly `n`.
pub const SLICE_QP: i32 = 28;

/// `chroma_qp_index_offset`: QP'c = 22, where a chroma DC level of `n` changes
/// every sample by exactly `n`.
pub const CHROMA_QP_OFFSET: i32 = -6;

/// `(level_idc, MaxFS)` from Table A-1, in increasing order (level 1b is
/// `level_idc` 11 with constraint_set3, or 9, and has the size of level 1).
const LEVELS: [(u8, u32); 18] = [
    (10, 99),
    (11, 396),
    (12, 396),
    (13, 396),
    (20, 396),
    (21, 792),
    (22, 1_620),
    (30, 1_620),
    (31, 3_600),
    (32, 5_120),
    (40, 8_192),
    (41, 8_192),
    (42, 8_704),
    (50, 22_080),
    (51, 36_864),
    (52, 36_864),
    (60, 139_264),
    (62, 139_264),
];

/// The macroblock budget of `level` (Table A-1's `MaxFS`), 1b included.
fn max_fs(level: u8) -> Option<u32> {
    let level = if level == 9 { 10 } else { level };
    LEVELS.iter().find(|(idc, _)| *idc == level).map(|(_, fs)| *fs)
}

/// Whether a picture of `width_mbs` x `height_mbs` fits `level`: the area
/// (`MaxFS`) and the side limit `sqrt(MaxFS * 8)`.
fn level_fits(level: u8, width_mbs: u32, height_mbs: u32) -> bool {
    let Some(fs) = max_fs(level) else { return false };
    let side = u64::from(fs) * 8;
    u64::from(width_mbs) * u64::from(height_mbs) <= u64::from(fs)
        && u64::from(width_mbs).pow(2) <= side
        && u64::from(height_mbs).pow(2) <= side
}

/// The level a picture of this size is announced at: the camera's own when it
/// holds the picture, else the smallest level that does (bounded at 6.2).
pub fn level_for(width_mbs: u32, height_mbs: u32, camera: Option<u8>) -> u8 {
    if let Some(level) = camera.filter(|&level| level_fits(level, width_mbs, height_mbs)) {
        return level;
    }
    LEVELS.iter().map(|(level, _)| *level).find(|&level| level_fits(level, width_mbs, height_mbs)).unwrap_or(62)
}

/// What a slate announces and codes against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Params {
    /// `profile_idc`.
    pub profile: u8,
    /// The constraint flags byte.
    pub constraints: u8,
    /// `level_idc`.
    pub level: u8,
    /// The SPS id the slate writes.
    pub sps_id: u8,
    /// The PPS id the slate writes.
    pub pps_id: u8,
    /// The visible width.
    pub width: u32,
    /// The visible height.
    pub height: u32,
    /// The coded width, in macroblocks.
    pub width_mbs: u32,
    /// The coded height, in macroblocks.
    pub height_mbs: u32,
}

impl Params {
    /// The parameters of a slate made after `camera`'s SPS (a NAL unit with
    /// its header byte), or, when there is none or it cannot be used, at
    /// `fallback` (width, height) as Constrained Baseline.
    pub fn after_camera(camera: Option<&[u8]>, fallback: (u32, u32)) -> Self {
        let read = camera.and_then(|nal| SpsInfo::parse(nal).ok()).filter(SpsInfo::usable);
        let known = read.is_some();
        let info = read.unwrap_or_else(|| SpsInfo::default_for(fallback.0, fallback.1));
        let (width_mbs, height_mbs) = (info.width.div_ceil(16), info.height.div_ceil(16));
        // The intra-only flag of the High profiles would forbid the P pictures.
        let constraints = (if info.profile >= 100 { info.constraints & !0x10 } else { info.constraints }) & 0xFC;
        // Ids apart from the camera's: a decoder keeps the camera's sets.
        let id = if known { (info.id.wrapping_add(1)) % 32 } else { 0 };
        Self {
            profile: info.profile,
            constraints,
            level: level_for(width_mbs, height_mbs, known.then_some(info.level)),
            sps_id: id,
            pps_id: id,
            width: info.width,
            height: info.height,
            width_mbs,
            height_mbs,
        }
    }

    /// The number of macroblocks of a picture.
    pub fn macroblocks(&self) -> usize {
        usize::try_from(u64::from(self.width_mbs) * u64::from(self.height_mbs)).unwrap_or(usize::MAX)
    }

    /// The SPS NAL unit (header byte included, no start code).
    pub fn sps_nal(&self) -> Vec<u8> {
        let mut w = BitWriter::with_capacity(48);
        w.bits(u32::from(self.profile), 8);
        w.bits(u32::from(self.constraints), 8);
        w.bits(u32::from(self.level), 8);
        w.ue(u32::from(self.sps_id));
        if matches!(self.profile, 100 | 110 | 122 | 244) {
            w.ue(1); // chroma_format_idc: 4:2:0
            w.ue(0); // bit_depth_luma_minus8
            w.ue(0); // bit_depth_chroma_minus8
            w.bit(false); // qpprime_y_zero_transform_bypass_flag
            w.bit(false); // seq_scaling_matrix_present_flag
        }
        w.ue(LOG2_MAX_FRAME_NUM - 4);
        w.ue(2); // pic_order_cnt_type
        w.ue(1); // max_num_ref_frames
        w.bit(false); // gaps_in_frame_num_value_allowed_flag
        w.ue(self.width_mbs - 1);
        w.ue(self.height_mbs - 1);
        w.bit(true); // frame_mbs_only_flag
        w.bit(true); // direct_8x8_inference_flag
        let (right, bottom) = ((self.width_mbs * 16 - self.width) / 2, (self.height_mbs * 16 - self.height) / 2);
        w.bit(right > 0 || bottom > 0); // frame_cropping_flag
        if right > 0 || bottom > 0 {
            w.ue(0);
            w.ue(right);
            w.ue(0);
            w.ue(bottom);
        }
        w.bit(true); // vui_parameters_present_flag
        w.bit(false); // aspect_ratio_info_present_flag
        w.bit(false); // overscan_info_present_flag
        w.bit(true); // video_signal_type_present_flag
        w.bits(5, 3); // video_format: unspecified
        w.bit(false); // video_full_range_flag
        w.bit(true); // colour_description_present_flag
        w.bits(1, 8); // colour_primaries: BT.709
        w.bits(1, 8); // transfer_characteristics: BT.709
        w.bits(1, 8); // matrix_coefficients: BT.709
        w.bit(false); // chroma_loc_info_present_flag
        w.bit(false); // timing_info_present_flag
        w.bit(false); // nal_hrd_parameters_present_flag
        w.bit(false); // vcl_hrd_parameters_present_flag
        w.bit(false); // pic_struct_present_flag
        w.bit(true); // bitstream_restriction_flag
        w.bit(true); // motion_vectors_over_pic_boundaries_flag
        w.ue(0); // max_bytes_per_pic_denom
        w.ue(0); // max_bits_per_mb_denom
        w.ue(15); // log2_max_mv_length_horizontal
        w.ue(15); // log2_max_mv_length_vertical
        w.ue(0); // max_num_reorder_frames
        w.ue(1); // max_dec_frame_buffering
        nal_unit(3, 7, &w.finish())
    }

    /// The PPS NAL unit.
    pub fn pps_nal(&self) -> Vec<u8> {
        let mut w = BitWriter::with_capacity(8);
        w.ue(u32::from(self.pps_id));
        w.ue(u32::from(self.sps_id));
        w.bit(false); // entropy_coding_mode_flag: CAVLC
        w.bit(false); // bottom_field_pic_order_in_frame_present_flag
        w.ue(0); // num_slice_groups_minus1
        w.ue(0); // num_ref_idx_l0_default_active_minus1
        w.ue(0); // num_ref_idx_l1_default_active_minus1
        w.bit(false); // weighted_pred_flag
        w.bits(0, 2); // weighted_bipred_idc
        w.se(SLICE_QP - 26); // pic_init_qp_minus26
        w.se(0); // pic_init_qs_minus26
        w.se(CHROMA_QP_OFFSET); // chroma_qp_index_offset
        w.bit(true); // deblocking_filter_control_present_flag
        w.bit(false); // constrained_intra_pred_flag
        w.bit(false); // redundant_pic_cnt_present_flag
        nal_unit(3, 8, &w.finish())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_level_follows_the_size() {
        assert_eq!(level_for(1, 1, None), 10);
    }

    #[test]
    fn levels_hold_their_sizes() {
        assert_eq!(level_for(80, 45, None), 31);
        assert_eq!(level_for(120, 68, None), 40); // 1080p
        assert_eq!(level_for(240, 135, None), 51); // 4K
        assert_eq!(level_for(512, 270, None), 60); // 8K
        // A camera's own level is kept when it holds the picture, raised when not.
        assert_eq!(level_for(120, 68, Some(42)), 42);
        assert_eq!(level_for(240, 135, Some(40)), 51);
        // Level 1b is kept as the camera wrote it.
        assert_eq!(level_for(11, 9, Some(9)), 9);
    }

    #[test]
    fn a_wide_picture_is_bounded_by_the_side_limit() {
        // 1 x 57 macroblocks is 57 of area, but a side over sqrt(396 * 8) = 56.
        assert!(!level_fits(20, 1, 57));
        assert!(level_fits(20, 1, 56));
    }
}
