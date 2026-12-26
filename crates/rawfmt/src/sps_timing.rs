//! What a bare video stream says about its own pace, from the sequence
//! parameter set's VUI: `timing_info` (ITU-T H.264 E.1.1, H.265 E.2.1), and the
//! fields of the H.264 slice header's prefix that depend on the SPS.
//!
//! Only the head of each SPS is walked, as far as the VUI's timing; the picture
//! size and the rest are the sample entry's business (`oxrtc-mp4`). A parameter
//! set that ends early, or says nothing sensible, gives `None`: the stream is
//! dated by `#fps=` or by its arrival instead.

use oxrtc_core::bits::{BitReader, Exhausted, rbsp};
use oxrtc_core::h265::profile_tier_level;

/// The most entries of a picture order count cycle (H.264 bounds it at 255).
const MAX_POC_CYCLE: u32 = 255;
/// The most short-term reference picture sets of an H.265 SPS.
const MAX_ST_RPS: u32 = 64;
/// The most long-term reference pictures an H.265 SPS lists.
const MAX_LT_REFS: u32 = 32;
/// The slowest and the fastest picture rate a VUI is believed to give.
const SLOWEST: (u64, u64) = (1, 10);
const FASTEST: (u64, u64) = (1000, 1);

/// A picture rate as numerator and denominator, in lowest terms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Rate {
    pub num: u32,
    pub den: u32,
}

impl Rate {
    /// `num / den` per second, in lowest terms, when it is a believable rate of
    /// pictures (a tenth of a picture a second to a thousand).
    pub fn new(num: u64, den: u64) -> Option<Self> {
        if num == 0 || den == 0 {
            return None;
        }
        let g = gcd(num, den);
        let (num, den) = (num / g, den / g);
        if num.checked_mul(SLOWEST.1)? < den.checked_mul(SLOWEST.0)? || num > den.checked_mul(FASTEST.0)? {
            return None;
        }
        Some(Self { num: u32::try_from(num).ok()?, den: u32::try_from(den).ok()? })
    }

    /// The pictures of `n` periods, in ticks of `clock` Hz, rounded: the same
    /// time whatever `n` is, with no drift from a step rounded once.
    pub fn ticks(self, n: u64, clock: u32) -> i64 {
        let n = i128::from(n) * i128::from(clock) * i128::from(self.den);
        let num = i128::from(self.num);
        i64::try_from((n * 2 + num) / (num * 2)).unwrap_or(i64::MAX)
    }
}

fn gcd(a: u64, b: u64) -> u64 {
    let (mut a, mut b) = (a, b);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a.max(1)
}

/// What an SPS tells a reader of the bare stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct SpsInfo {
    /// The picture rate the VUI declares, when it declares a believable one.
    pub rate: Option<Rate>,
    /// H.264: no picture is a field, so no pair of fields makes one frame.
    pub frame_mbs_only: bool,
    /// H.264: the three colour planes are coded apart (`colour_plane_id` in
    /// each slice header).
    pub separate_planes: bool,
    /// H.264: the bits of `frame_num`.
    pub frame_num_bits: u32,
}

fn is_high(profile: u8) -> bool {
    matches!(profile, 100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135)
}

/// The H.264 SPS NAL unit (header byte included), read as far as its timing.
pub(crate) fn h264_sps(nal: &[u8]) -> Option<SpsInfo> {
    if nal.first().map(|b| b & 0x1f) != Some(7) {
        return None;
    }
    h264_walk(nal.get(1..)?).ok()
}

fn h264_walk(payload: &[u8]) -> Result<SpsInfo, Exhausted> {
    let data = rbsp(payload);
    let mut r = BitReader::new(&data);
    let profile = r.u8(8)?;
    r.skip(16)?; // constraint flags, level_idc
    r.ue()?; // seq_parameter_set_id
    let mut separate_planes = false;
    if is_high(profile) {
        let chroma_format = r.ue()?;
        if chroma_format == 3 {
            separate_planes = r.bit()?;
        }
        r.ue()?; // bit_depth_luma_minus8
        r.ue()?; // bit_depth_chroma_minus8
        r.bit()?; // qpprime_y_zero_transform_bypass_flag
        if r.bit()? {
            for i in 0..(if chroma_format == 3 { 12 } else { 8 }) {
                if r.bit()? {
                    r.skip_scaling_list(if i < 6 { 16 } else { 64 })?;
                }
            }
        }
    }
    let frame_num_bits = r.ue()?.saturating_add(4);
    if frame_num_bits > 16 {
        return Err(Exhausted);
    }
    match r.ue()? {
        0 => {
            r.ue()?; // log2_max_pic_order_cnt_lsb_minus4
        }
        1 => {
            r.bit()?;
            r.se()?;
            r.se()?;
            let cycle = r.ue()?;
            if cycle > MAX_POC_CYCLE {
                return Err(Exhausted);
            }
            for _ in 0..cycle {
                r.se()?;
            }
        }
        _ => {}
    }
    r.ue()?; // max_num_ref_frames
    r.bit()?; // gaps_in_frame_num_value_allowed_flag
    r.ue()?; // pic_width_in_mbs_minus1
    r.ue()?; // pic_height_in_map_units_minus1
    let frame_mbs_only = r.bit()?;
    if !frame_mbs_only {
        r.bit()?; // mb_adaptive_frame_field_flag
    }
    r.bit()?; // direct_8x8_inference_flag
    if r.bit()? {
        for _ in 0..4 {
            r.ue()?; // frame_crop_*_offset
        }
    }
    let mut info = SpsInfo { rate: None, frame_mbs_only, separate_planes, frame_num_bits };
    if r.bit()? {
        // vui_parameters
        if r.bit()? && r.u8(8)? == 255 {
            r.skip(32)?; // sar_width, sar_height
        }
        if r.bit()? {
            r.bit()?; // overscan_appropriate_flag
        }
        if r.bit()? {
            r.skip(4)?; // video_format, video_full_range_flag
            if r.bit()? {
                r.skip(24)?;
            }
        }
        if r.bit()? {
            r.ue()?;
            r.ue()?; // chroma_sample_loc_type_*_field
        }
        if r.bit()? {
            let units = r.bits(32)?;
            let scale = r.bits(32)?;
            // A frame is two ticks: the VUI counts fields (E.2.1).
            info.rate = Rate::new(scale, units.saturating_mul(2));
        }
    }
    Ok(info)
}

/// The H.265 SPS NAL unit (two header bytes included), read as far as its timing.
pub(crate) fn h265_sps(nal: &[u8]) -> Option<SpsInfo> {
    if nal.first().map(|b| (b >> 1) & 0x3f) != Some(33) {
        return None;
    }
    h265_walk(nal.get(2..)?).ok()
}

fn h265_walk(payload: &[u8]) -> Result<SpsInfo, Exhausted> {
    let data = rbsp(payload);
    let mut r = BitReader::new(&data);
    r.skip(4)?; // sps_video_parameter_set_id
    let max_sub_layers_minus1 = r.u8(3)?;
    r.bit()?; // sps_temporal_id_nesting_flag
    profile_tier_level(&mut r, max_sub_layers_minus1)?;
    r.ue()?; // sps_seq_parameter_set_id
    if r.ue()? == 3 {
        r.bit()?; // separate_colour_plane_flag
    }
    r.ue()?;
    r.ue()?; // pic_width, pic_height
    if r.bit()? {
        for _ in 0..4 {
            r.ue()?; // conf_win_*_offset
        }
    }
    r.ue()?;
    r.ue()?; // bit depths
    let lsb_bits = r.ue()?.saturating_add(4);
    if lsb_bits > 16 {
        return Err(Exhausted);
    }
    let all_layers = r.bit()?;
    for _ in (if all_layers { 0 } else { max_sub_layers_minus1 })..=max_sub_layers_minus1 {
        r.ue()?;
        r.ue()?;
        r.ue()?; // sps_max_dec_pic_buffering, num_reorder_pics, latency_increase
    }
    for _ in 0..6 {
        r.ue()?; // block sizes and transform hierarchy depths
    }
    if r.bit()? && r.bit()? {
        scaling_list_data(&mut r)?;
    }
    r.skip(2)?; // amp_enabled_flag, sample_adaptive_offset_enabled_flag
    if r.bit()? {
        r.skip(8)?; // pcm bit depths
        r.ue()?;
        r.ue()?;
        r.bit()?; // pcm_loop_filter_disabled_flag
    }
    short_term_sets(&mut r)?;
    if r.bit()? {
        let n = r.ue()?;
        if n > MAX_LT_REFS {
            return Err(Exhausted);
        }
        for _ in 0..n {
            r.skip(usize::try_from(lsb_bits).map_err(|_| Exhausted)? + 1)?; // lt_ref_pic_poc_lsb_sps, used_by_curr_pic_lt_sps_flag
        }
    }
    r.skip(2)?; // sps_temporal_mvp_enabled_flag, strong_intra_smoothing_enabled_flag
    let mut info = SpsInfo { frame_mbs_only: true, ..SpsInfo::default() };
    if r.bit()? {
        if r.bit()? && r.u8(8)? == 255 {
            r.skip(32)?;
        }
        if r.bit()? {
            r.bit()?;
        }
        if r.bit()? {
            r.skip(4)?;
            if r.bit()? {
                r.skip(24)?;
            }
        }
        if r.bit()? {
            r.ue()?;
            r.ue()?;
        }
        r.skip(3)?; // neutral_chroma_indication_flag, field_seq_flag, frame_field_info_present_flag
        if r.bit()? {
            for _ in 0..4 {
                r.ue()?; // default_display_window offsets
            }
        }
        if r.bit()? {
            let units = r.bits(32)?;
            let scale = r.bits(32)?;
            info.rate = Rate::new(scale, units);
        }
    }
    Ok(info)
}

/// `scaling_list_data` (H.265 7.3.4), passed over.
fn scaling_list_data(r: &mut BitReader<'_>) -> Result<(), Exhausted> {
    for size_id in 0..4u32 {
        let step = if size_id == 3 { 3 } else { 1 };
        for _ in (0..6).step_by(step) {
            if !r.bit()? {
                r.ue()?; // scaling_list_pred_matrix_id_delta
                continue;
            }
            if size_id > 1 {
                r.se()?; // scaling_list_dc_coef_minus8
            }
            for _ in 0..64.min(1usize << (4 + (size_id << 1))) {
                r.se()?;
            }
        }
    }
    Ok(())
}

/// The short-term reference picture sets of an SPS (H.265 7.3.7), passed over.
fn short_term_sets(r: &mut BitReader<'_>) -> Result<(), Exhausted> {
    let count = r.ue()?;
    if count > MAX_ST_RPS {
        return Err(Exhausted);
    }
    let mut deltas: Vec<u32> = Vec::new();
    for idx in 0..count {
        let inter = idx != 0 && r.bit()?;
        if inter {
            r.bit()?; // delta_rps_sign
            r.ue()?; // abs_delta_rps_minus1
            let reference =
                deltas.get(usize::try_from(idx).map_err(|_| Exhausted)?.wrapping_sub(1)).copied().ok_or(Exhausted)?;
            let mut used = 0;
            for _ in 0..=reference {
                let used_by_curr = r.bit()?;
                if used_by_curr || r.bit()? {
                    used += 1;
                }
            }
            deltas.push(used);
        } else {
            let negative = r.ue()?;
            let positive = r.ue()?;
            if negative > 16 || positive > 16 {
                return Err(Exhausted);
            }
            for _ in 0..negative + positive {
                r.ue()?; // delta_poc_s*_minus1
                r.bit()?; // used_by_curr_pic_s*_flag
            }
            deltas.push(negative + positive);
        }
    }
    Ok(())
}

/// The fields of an H.264 slice header that tell its picture from the next:
/// read with the SPS of the stream (the single one a bare stream announces).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SliceHead {
    pub first_mb: u32,
    /// `Some(bottom)` when the slice is of a field.
    pub field: Option<bool>,
}

/// The head of an H.264 slice NAL unit (type 1 or 5, header byte included).
pub(crate) fn h264_slice_head(nal: &[u8], sps: &SpsInfo) -> Option<SliceHead> {
    let payload = nal.get(1..nal.len().min(1 + 24))?;
    let data = rbsp(payload);
    let mut r = BitReader::new(&data);
    let first_mb = r.ue().ok()?;
    r.ue().ok()?; // slice_type
    r.ue().ok()?; // pic_parameter_set_id
    if sps.separate_planes {
        r.skip(2).ok()?; // colour_plane_id
    }
    r.skip(usize::try_from(sps.frame_num_bits).ok()?).ok()?; // frame_num
    let field = if sps.frame_mbs_only {
        None
    } else if r.bit().ok()? {
        Some(r.bit().ok()?)
    } else {
        None
    };
    Some(SliceHead { first_mb, field })
}

#[cfg(test)]
#[path = "sps_timing_tests.rs"]
mod tests;
