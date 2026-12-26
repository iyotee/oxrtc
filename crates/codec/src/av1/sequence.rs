//! The AV1 sequence header OBU (specification 5.5): everything a gateway needs
//! to configure a decoder and to write `av1C` and a codec string.
//!
//! The header has fields in a fixed order with three variable-length sections:
//! the timing and decoder model information (read and skipped here, because
//! what comes after depends on their sizes), the operating points (only point 0
//! is kept, the one a decoder that does not choose plays), and the colour
//! configuration. Fields after the colour configuration are not read.

use oxrtc_core::bits::BitReader;

use crate::webvideo::VideoError;

/// `color_primaries` BT.709 (CICP 1), with sRGB transfer (13) and identity
/// matrix (0) the colour configuration is full-range 4:4:4.
const CP_BT_709: u8 = 1;
const TC_SRGB: u8 = 13;
const MC_IDENTITY: u8 = 0;
/// The "unspecified" colour code of ITU-T H.273.
const UNSPECIFIED: u8 = 2;

/// The colour configuration (5.5.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColorConfig {
    /// `high_bitdepth`.
    pub high_bitdepth: bool,
    /// `twelve_bit` (only profile 2 can set it).
    pub twelve_bit: bool,
    /// 8, 10 or 12.
    pub bit_depth: u8,
    /// `mono_chrome`.
    pub mono_chrome: bool,
    /// `color_description_present_flag`.
    pub color_description_present: bool,
    /// `color_primaries` (2 when the stream does not say).
    pub color_primaries: u8,
    /// `transfer_characteristics`.
    pub transfer_characteristics: u8,
    /// `matrix_coefficients`.
    pub matrix_coefficients: u8,
    /// `color_range`: full range when set.
    pub color_range: bool,
    /// `subsampling_x`.
    pub subsampling_x: bool,
    /// `subsampling_y`.
    pub subsampling_y: bool,
    /// `chroma_sample_position`: 0 unknown, 1 vertical, 2 co-located.
    pub chroma_sample_position: u8,
    /// `separate_uv_delta_q`.
    pub separate_uv_delta_q: bool,
}

/// A sequence header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SequenceHeader {
    /// `seq_profile`: 0 Main, 1 High, 2 Professional.
    pub profile: u8,
    /// `still_picture`.
    pub still_picture: bool,
    /// `reduced_still_picture_header`.
    pub reduced_still_picture_header: bool,
    /// `timing_info_present_flag`.
    pub timing_info_present: bool,
    /// `equal_picture_interval` (false when there is no timing information).
    pub equal_picture_interval: bool,
    /// `decoder_model_info_present_flag`.
    pub decoder_model_info_present: bool,
    /// How many operating points the header lists.
    pub operating_points: u8,
    /// `operating_point_idc[0]`.
    pub operating_point_idc: u16,
    /// `seq_level_idx[0]`.
    pub level_idx: u8,
    /// `seq_tier[0]`: the high tier (only above level index 7).
    pub tier_high: bool,
    /// The largest picture's width.
    pub max_width: u32,
    /// The largest picture's height.
    pub max_height: u32,
    /// `frame_id_numbers_present_flag`.
    pub frame_id_numbers_present: bool,
    /// The colour configuration.
    pub color: ColorConfig,
}

/// `timing_info()` (5.5.3): returns `equal_picture_interval`.
fn timing_info(r: &mut BitReader<'_>) -> Result<bool, VideoError> {
    r.skip(64)?; // num_units_in_display_tick, time_scale
    let equal = r.bit()?;
    if equal {
        // num_ticks_per_picture_minus_1, uvlc(): leading zeros, then as many bits.
        let mut zeros = 0usize;
        while !r.bit()? {
            zeros += 1; // bounded by the data: the reader fails at its end
        }
        if zeros < 32 {
            r.skip(zeros)?;
        }
    }
    Ok(equal)
}

fn color_config(r: &mut BitReader<'_>, profile: u8) -> Result<ColorConfig, VideoError> {
    let high_bitdepth = r.bit()?;
    let twelve_bit = profile == 2 && high_bitdepth && r.bit()?;
    let bit_depth = match (high_bitdepth, twelve_bit) {
        (false, _) => 8,
        (true, false) => 10,
        (true, true) => 12,
    };
    let mono_chrome = profile != 1 && r.bit()?;
    let color_description_present = r.bit()?;
    let (color_primaries, transfer_characteristics, matrix_coefficients) = if color_description_present {
        (r.u8(8)?, r.u8(8)?, r.u8(8)?)
    } else {
        (UNSPECIFIED, UNSPECIFIED, UNSPECIFIED)
    };
    let mut c = ColorConfig {
        high_bitdepth,
        twelve_bit,
        bit_depth,
        mono_chrome,
        color_description_present,
        color_primaries,
        transfer_characteristics,
        matrix_coefficients,
        color_range: false,
        subsampling_x: true,
        subsampling_y: true,
        chroma_sample_position: 0,
        separate_uv_delta_q: false,
    };
    if mono_chrome {
        c.color_range = r.bit()?;
        return Ok(c);
    }
    if (color_primaries, transfer_characteristics, matrix_coefficients) == (CP_BT_709, TC_SRGB, MC_IDENTITY) {
        (c.color_range, c.subsampling_x, c.subsampling_y) = (true, false, false);
    } else {
        c.color_range = r.bit()?;
        match profile {
            0 => {}
            1 => (c.subsampling_x, c.subsampling_y) = (false, false),
            _ if bit_depth == 12 => {
                c.subsampling_x = r.bit()?;
                c.subsampling_y = if c.subsampling_x { r.bit()? } else { false };
            }
            _ => (c.subsampling_x, c.subsampling_y) = (true, false),
        }
        if c.subsampling_x && c.subsampling_y {
            c.chroma_sample_position = r.u8(2)?;
        }
    }
    c.separate_uv_delta_q = r.bit()?;
    Ok(c)
}

/// Reads a sequence header OBU's payload.
pub fn parse_sequence_header(payload: &[u8]) -> Result<SequenceHeader, VideoError> {
    let mut r = BitReader::new(payload);
    let profile = r.u8(3)?;
    if profile > 2 {
        return Err(VideoError::Unsupported("AV1 seq_profile above 2 is reserved"));
    }
    let still_picture = r.bit()?;
    let reduced = r.bit()?;
    if reduced && !still_picture {
        return Err(VideoError::Invalid("AV1 reduced_still_picture_header without still_picture"));
    }
    let (mut timing, mut equal, mut model, mut points) = (false, false, false, 1u8);
    let (mut idc, mut level_idx, mut tier_high) = (0u16, 0u8, false);
    if reduced {
        level_idx = r.u8(5)?;
    } else {
        timing = r.bit()?;
        let mut buffer_delay_bits = 0usize;
        if timing {
            equal = timing_info(&mut r)?;
            model = r.bit()?;
            if model {
                buffer_delay_bits = r.u8(5)?.into(); // buffer_delay_length_minus_1
                r.skip(32)?; // num_units_in_decoding_tick
                r.skip(10)?; // buffer_removal_time_length_minus_1, frame_presentation_time_length_minus_1
                buffer_delay_bits += 1;
            }
        }
        let display_delay = r.bit()?; // initial_display_delay_present_flag
        points = r.u8(5)? + 1;
        for i in 0..points {
            let point_idc = r.bits(12)? as u16;
            let level = r.u8(5)?;
            let high = level > 7 && r.bit()?;
            if model && r.bit()? {
                r.skip(2 * buffer_delay_bits + 1)?; // decoder_buffer_delay, encoder_buffer_delay, low_delay_mode_flag
            }
            if display_delay && r.bit()? {
                r.skip(4)?;
            }
            if i == 0 {
                (idc, level_idx, tier_high) = (point_idc, level, high);
            }
        }
    }
    let width_bits = r.u8(4)? as u32 + 1;
    let height_bits = r.u8(4)? as u32 + 1;
    let max_width = r.bits(width_bits)? as u32 + 1;
    let max_height = r.bits(height_bits)? as u32 + 1;
    let frame_id_numbers_present = !reduced && r.bit()?;
    if frame_id_numbers_present {
        r.skip(7)?; // delta_frame_id_length_minus_2, additional_frame_id_length_minus_1
    }
    r.skip(3)?; // use_128x128_superblock, enable_filter_intra, enable_intra_edge_filter
    if !reduced {
        r.skip(4)?; // interintra, masked compound, warped motion, dual filter
        let order_hint = r.bit()?;
        if order_hint {
            r.skip(2)?; // enable_jnt_comp, enable_ref_frame_mvs
        }
        let screen_tools = if r.bit()? { true } else { r.bit()? }; // seq_choose_screen_content_tools, or the forced value
        if screen_tools && !r.bit()? {
            r.skip(1)?; // seq_force_integer_mv, when seq_choose_integer_mv is 0
        }
        if order_hint {
            r.skip(3)?; // order_hint_bits_minus_1
        }
    }
    r.skip(3)?; // enable_superres, enable_cdef, enable_restoration
    let color = color_config(&mut r, profile)?;
    Ok(SequenceHeader {
        profile,
        still_picture,
        reduced_still_picture_header: reduced,
        timing_info_present: timing,
        equal_picture_interval: equal,
        decoder_model_info_present: model,
        operating_points: points,
        operating_point_idc: idc,
        level_idx,
        tier_high,
        max_width,
        max_height,
        frame_id_numbers_present,
        color,
    })
}
