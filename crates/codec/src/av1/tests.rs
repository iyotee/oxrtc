use super::*;
use crate::webvideo::VideoError;
use crate::webvideo::testbits::Bits;

/// The `configOBUs` of the `av1C` MediaMTX 1.21.3 serves for a 640x360 clip (WEB1):
/// the sequence header OBU libaom wrote, with its size field.
const MEDIAMTX_OBU: [u8; 13] = [0x0a, 0x0b, 0, 0, 0, 0x0c, 0xc4, 0xff, 0x67, 0x36, 0xbe, 0x40, 0x10];

/// A sequence header payload written from the specification's table (5.5.1):
/// `ops` is the (idc, level, tier) of each operating point, `model` adds the
/// timing and decoder model information, `color` appends the colour configuration.
fn header(
    profile: u8,
    ops: &[(u16, u8, bool)],
    model: bool,
    (w, h): (u32, u32),
    color: impl FnOnce(Bits) -> Bits,
) -> Vec<u8> {
    let mut b = Bits::default().put(u64::from(profile), 3).put(0, 2); // still_picture 0, reduced 0
    b = b.put(u64::from(model), 1); // timing_info_present_flag
    if model {
        // num_units_in_display_tick, time_scale, equal_picture_interval 1, num_ticks_per_picture_minus_1 (uvlc 0b00101 = 4)
        b = b.put(1, 32).put(25, 32).put(1, 1).put(0b00101, 5);
        // decoder_model_info_present_flag 1: buffer_delay_length_minus_1 7, 32-bit tick, two 5-bit lengths.
        b = b.put(1, 1).put(7, 5).put(1, 32).put(0, 5).put(0, 5);
    }
    b = b.put(1, 1).put(ops.len() as u64 - 1, 5); // initial_display_delay_present_flag, operating_points_cnt_minus_1
    for &(idc, level, high) in ops {
        b = b.put(u64::from(idc), 12).put(u64::from(level), 5);
        if level > 7 {
            b = b.put(u64::from(high), 1);
        }
        if model {
            b = b.put(1, 1).put(0xAA, 8).put(0x55, 8).put(1, 1); // present: decoder and encoder delay (8 bits each), low_delay
        }
        b = b.put(1, 1).put(9, 4); // initial_display_delay_present_for_this_op, initial_display_delay_minus_1
    }
    b = b.put(15, 4).put(15, 4).put(u64::from(w - 1), 16).put(u64::from(h - 1), 16);
    b = b.put(0, 1); // frame_id_numbers_present_flag
    b = b.put(0b101, 3); // use_128x128_superblock, enable_filter_intra, enable_intra_edge_filter
    b = b.put(0, 4).put(1, 1).put(1, 2); // tools, enable_order_hint, jnt_comp and ref_frame_mvs
    b = b.put(1, 1); // seq_choose_screen_content_tools
    b = b.put(1, 1); // seq_choose_integer_mv
    b = b.put(0b110, 3); // order_hint_bits_minus_1
    b = b.put(0, 3); // superres, cdef, restoration
    color(b).put(0, 1).put(1, 1).done() // film_grain_params_present 0, then a trailing bit
}

/// An 8-bit 4:2:0 colour configuration with no description and limited range.
fn plain_color(b: Bits) -> Bits {
    b.put(0, 1).put(0, 1).put(0, 1).put(0, 1).put(0, 2).put(0, 1) // high_bitdepth, mono, description, range, position, separate_uv_delta_q
}

#[test]
fn the_reference_sequence_header_reads_back_to_its_picture() {
    let obu = obu::read_obu(&MEDIAMTX_OBU, 0).expect("obu");
    assert_eq!((obu.kind, obu.has_size_field, obu.payload.len()), (obu::SEQUENCE_HEADER, true, 11));
    let seq = parse_sequence_header(obu.payload).expect("sequence header");
    assert_eq!((seq.profile, seq.level_idx, seq.tier_high), (0, 1, false));
    assert_eq!((seq.max_width, seq.max_height), (640, 360));
    assert_eq!(
        (seq.color.bit_depth, seq.color.mono_chrome, seq.color.subsampling_x, seq.color.subsampling_y),
        (8, false, true, true)
    );
    assert_eq!(seq.codec_string(), "av01.0.01M.08");
    let av1c = seq.av1c(&obu.sized());
    // The four bytes of MediaMTX's av1C are 81 01 0c 00.
    assert_eq!(av1c.payload()[..4], [0x81, 0x01, 0x0c, 0x00]);
    assert_eq!(av1c.payload()[4..], MEDIAMTX_OBU);
    assert_eq!(Av1c::parse_payload(&av1c.payload()), Ok(av1c.clone()));
    assert_eq!(&av1c.to_box()[4..8], b"av1C");
    assert!(params(&av1c.config_obus).is_ok());
}

#[test]
fn leb128_reads_and_writes_the_same_numbers() {
    for value in [0u32, 1, 127, 128, 300, 16_383, 16_384, 0x1F_FFFF, u32::MAX] {
        let mut out = Vec::new();
        write_leb128(value, &mut out);
        assert_eq!(read_leb128(&out), Ok((value, out.len())), "{value}");
    }
    assert_eq!(read_leb128(&[0x80, 0x80]), Err(VideoError::Truncated));
    assert_eq!(read_leb128(&[]), Err(VideoError::Truncated));
    assert!(matches!(read_leb128(&[0xFF; 8]), Err(VideoError::Invalid(_))), "nine bytes");
    assert!(matches!(read_leb128(&[0xFF, 0xFF, 0xFF, 0xFF, 0x7F]), Err(VideoError::Invalid(_))), "beyond 32 bits");
    // Non-minimal encodings are legal: 1 written in two bytes.
    assert_eq!(read_leb128(&[0x81, 0x00]), Ok((1, 2)));
}

#[test]
fn an_obu_header_gives_its_type_extension_and_size() {
    // type 6 (FRAME), extension (temporal 2, spatial 1), has size 3: payload 7 8 9.
    let data = [0x36, (2 << 5) | (1 << 3), 3, 7, 8, 9, 0xAA];
    let o = obu::read_obu(&data, 0).expect("obu");
    assert_eq!((o.kind, o.extension, o.temporal_id, o.spatial_id, o.has_size_field), (obu::FRAME, true, 2, 1, true));
    assert_eq!((o.payload, o.raw.len()), (&[7u8, 8, 9][..], 6));
    assert_eq!(o.sized(), data[..6].to_vec());
}

#[test]
fn an_obu_without_a_size_runs_to_the_end_and_gets_one_when_sized() {
    let data = [0x30, 1, 2, 3, 4]; // type 6, no extension, no size field
    let o = obu::read_obu(&data, 0).expect("obu");
    assert_eq!((o.has_size_field, o.payload), (false, &[1u8, 2, 3, 4][..]));
    assert_eq!(o.sized(), vec![0x32, 4, 1, 2, 3, 4]);
    let with_ext = [0x34, 0x28, 9]; // type 6, extension byte, no size: payload 9
    assert_eq!(obu::read_obu(&with_ext, 0).expect("obu").sized(), vec![0x36, 0x28, 1, 9]);
}

#[test]
fn a_forbidden_bit_a_cut_size_and_a_cut_extension_are_refused() {
    assert!(matches!(obu::read_obu(&[0x80, 0], 0), Err(VideoError::Invalid(_))));
    assert_eq!(obu::read_obu(&[0x32, 5, 1, 2], 0), Err(VideoError::Truncated));
    assert_eq!(obu::read_obu(&[0x36], 0), Err(VideoError::Truncated));
    assert_eq!(obu::read_obu(&[], 0), Err(VideoError::Truncated));
}

#[test]
fn a_run_of_obus_is_read_whole_and_bounded() {
    let mut data = Vec::new();
    for _ in 0..MAX_OBUS {
        data.extend_from_slice(&[0x7A, 0]); // padding OBU, size 0
    }
    assert_eq!(parse_obus(&data).expect("obus").len(), MAX_OBUS);
    data.extend_from_slice(&[0x7A, 0]);
    assert!(matches!(parse_obus(&data), Err(VideoError::Invalid(_))));
    assert!(matches!(split_temporal_units(&data), Err(VideoError::Invalid(_))));
}

#[test]
fn a_stream_is_cut_at_its_temporal_delimiters_and_the_pieces_add_up() {
    let mut stream = vec![0x32, 1, 0xAA]; // the end of a unit, cut: a frame OBU with no delimiter before it
    stream.extend_from_slice(&[0x12, 0, 0x32, 2, 1, 2]); // TD, frame
    stream.extend_from_slice(&[0x12, 0, 0x32, 1, 3, 0x32, 1, 4]); // TD, frame, frame
    let units = split_temporal_units(&stream).expect("units");
    assert_eq!(units.len(), 3);
    assert_eq!(units.iter().map(|u| u.len()).sum::<usize>(), stream.len());
    assert!(!analyze(units[0], None).expect("first").starts_with_delimiter);
    assert!(analyze(units[2], None).expect("last").starts_with_delimiter);
    assert_eq!(analyze(units[2], None).expect("last").obus, 3);
    assert!(split_temporal_units(&[]).expect("empty").is_empty());
}

#[test]
fn the_frame_start_tells_key_inter_hidden_and_existing_frames() {
    // show_existing_frame 0, frame_type 0 (KEY), show_frame 1.
    let key = parse_frame_start(&Bits::default().put(0, 1).put(0, 2).put(1, 1).done(), false).expect("key");
    assert_eq!(
        (key.frame_type, key.show_frame, key.showable_frame, key.is_key_frame()),
        (Some(FrameType::Key), true, false, true)
    );
    // INTER, shown: showable_frame is implied.
    let inter = parse_frame_start(&Bits::default().put(0, 1).put(1, 2).put(1, 1).done(), false).expect("inter");
    assert_eq!((inter.frame_type, inter.showable_frame, inter.is_key_frame()), (Some(FrameType::Inter), true, false));
    // A hidden KEY frame (forward key frame) is not a start, and says it may be shown later.
    let hidden =
        parse_frame_start(&Bits::default().put(0, 1).put(0, 2).put(0, 1).put(1, 1).done(), false).expect("hidden");
    assert_eq!((hidden.show_frame, hidden.showable_frame, hidden.is_key_frame()), (false, true, false));
    // INTRA_ONLY and SWITCH.
    let types: Vec<_> = [2u64, 3]
        .iter()
        .map(|&t| {
            parse_frame_start(&Bits::default().put(0, 1).put(t, 2).put(1, 1).done(), false).expect("frame").frame_type
        })
        .collect();
    assert_eq!(types, vec![Some(FrameType::IntraOnly), Some(FrameType::Switch)]);
    // show_existing_frame 1, slot 6.
    let existing = parse_frame_start(&Bits::default().put(1, 1).put(6, 3).done(), false).expect("existing");
    assert_eq!(
        (existing.show_existing_frame, existing.frame_to_show_map_idx, existing.show_frame, existing.frame_type),
        (true, 6, true, None)
    );
    assert!(!existing.is_key_frame());
    // A reduced still picture header has no fields: a shown key frame.
    assert!(parse_frame_start(&[], true).expect("still").is_key_frame());
    assert_eq!(parse_frame_start(&[], false), Err(VideoError::Truncated));
}

#[test]
fn a_unit_with_a_sequence_header_and_a_key_frame_is_a_start() {
    let mut unit = vec![0x12, 0x00]; // temporal delimiter
    unit.extend_from_slice(&MEDIAMTX_OBU);
    unit.extend_from_slice(&[0x32, 1, 0x10]); // OBU_FRAME: show_existing 0, KEY, show_frame 1 (0b0001_0000)
    let info = analyze(&unit, None).expect("unit");
    assert_eq!((info.obus, info.starts_with_delimiter, info.shown(), info.is_key_frame()), (3, true, 1, true));
    let (seq, obu) = info.sequence.expect("sequence header");
    assert_eq!((seq.max_width, obu), (640, MEDIAMTX_OBU.to_vec()));
    // The same unit without a sequence header: still a key frame, and no config.
    let bare = analyze(&unit[unit.len() - 3..], Some(&seq)).expect("bare");
    assert!(bare.is_key_frame() && bare.sequence.is_none());
}

#[test]
fn extension_ids_are_summarized_per_unit() {
    let unit = [0x12, 0, 0x36, (3 << 5) | (2 << 3), 1, 0x10, 0x36, (1 << 5) | (1 << 3), 1, 0x30];
    let info = analyze(&unit, None).expect("unit");
    assert_eq!((info.max_temporal_id, info.max_spatial_id, info.frames.len()), (3, 2, 2));
}

#[test]
fn a_simple_header_reads_its_size_level_and_colour() {
    let data = header(0, &[(0, 4, false)], false, (1920, 1080), plain_color);
    let seq = parse_sequence_header(&data).expect("header");
    assert_eq!(
        (seq.max_width, seq.max_height, seq.level_idx, seq.tier_high, seq.operating_points),
        (1920, 1080, 4, false, 1)
    );
    assert_eq!((seq.color.bit_depth, seq.color.subsampling_x, seq.color.subsampling_y), (8, true, true));
    assert_eq!(seq.codec_string(), "av01.0.04M.08");
}

#[test]
fn timing_and_decoder_model_information_is_skipped_to_the_right_place() {
    // Two operating points, the first at level 12 in the high tier, with decoder model data in each.
    let ops = [(0x103, 12u8, true), (0x101, 8, false)];
    for model in [false, true] {
        let seq = parse_sequence_header(&header(0, &ops, model, (3840, 2160), plain_color)).expect("header");
        assert_eq!((seq.timing_info_present, seq.decoder_model_info_present), (model, model));
        assert_eq!(seq.equal_picture_interval, model);
        assert_eq!((seq.operating_points, seq.operating_point_idc, seq.level_idx, seq.tier_high), (2, 0x103, 12, true));
        assert_eq!((seq.max_width, seq.max_height), (3840, 2160), "model {model}");
        assert_eq!(seq.codec_string(), "av01.0.12H.08");
    }
}

#[test]
fn the_colour_configuration_by_profile() {
    // Profile 0, 10-bit, with a description (BT.2020, PQ, BT.2020 non-constant), full range, 4:2:0 co-located.
    let ten = header(0, &[(0, 8, false)], false, (640, 360), |b| {
        b.put(1, 1).put(0, 1).put(1, 1).put(9, 8).put(16, 8).put(9, 8).put(1, 1).put(2, 2).put(0, 1)
    });
    let c = parse_sequence_header(&ten).expect("header").color;
    assert_eq!((c.bit_depth, c.color_primaries, c.transfer_characteristics, c.matrix_coefficients), (10, 9, 16, 9));
    assert_eq!((c.color_range, c.subsampling_x, c.subsampling_y, c.chroma_sample_position), (true, true, true, 2));
    // Profile 1 is 4:4:4 and never reads mono_chrome.
    let high = header(1, &[(0, 8, false)], false, (640, 360), |b| b.put(0, 1).put(0, 1).put(0, 1).put(0, 1));
    let c = parse_sequence_header(&high).expect("header").color;
    assert_eq!((c.subsampling_x, c.subsampling_y, c.mono_chrome), (false, false, false));
    // Profile 2, 12-bit: the subsampling is spelled, here 4:2:2 (x set, y clear).
    let pro = header(2, &[(0, 8, false)], false, (640, 360), |b| {
        b.put(1, 1).put(1, 1).put(0, 1).put(0, 1).put(0, 1).put(1, 1).put(0, 1).put(0, 1)
    });
    let c = parse_sequence_header(&pro).expect("header").color;
    assert_eq!((c.bit_depth, c.subsampling_x, c.subsampling_y), (12, true, false));
    // Profile 2, 10-bit: 4:2:2 without being spelled.
    let ten422 = header(2, &[(0, 8, false)], false, (640, 360), |b| {
        b.put(1, 1).put(0, 1).put(0, 1).put(0, 1).put(0, 1).put(0, 1).put(0, 1)
    });
    let c = parse_sequence_header(&ten422).expect("header").color;
    assert_eq!((c.bit_depth, c.subsampling_x, c.subsampling_y), (10, true, false));
    // Monochrome: full stop after the range.
    let mono = header(0, &[(0, 8, false)], false, (640, 360), |b| b.put(0, 1).put(1, 1).put(0, 1).put(1, 1).put(0, 1));
    let c = parse_sequence_header(&mono).expect("header").color;
    assert_eq!((c.mono_chrome, c.color_range, c.subsampling_x, c.subsampling_y), (true, true, true, true));
    // sRGB: BT.709 primaries, sRGB transfer, identity matrix: full range 4:4:4 with no flags to read.
    let srgb = header(1, &[(0, 8, false)], false, (640, 360), |b| {
        b.put(0, 1).put(0, 1).put(1, 1).put(1, 8).put(13, 8).put(0, 8).put(0, 1)
    });
    let c = parse_sequence_header(&srgb).expect("header").color;
    assert_eq!((c.color_range, c.subsampling_x, c.subsampling_y), (true, false, false));
}

#[test]
fn a_reduced_still_picture_header_is_one_level_and_a_size() {
    // profile 0, still_picture 1, reduced 1, level 5, size 100x50, tools, colour.
    let mut b = Bits::default().put(0, 3).put(1, 1).put(1, 1).put(5, 5).put(15, 4).put(15, 4).put(99, 16).put(49, 16);
    b = b.put(0b101, 3).put(0, 3);
    let data = plain_color(b).put(0, 1).put(1, 1).done();
    let seq = parse_sequence_header(&data).expect("header");
    assert_eq!(
        (seq.still_picture, seq.reduced_still_picture_header, seq.level_idx, seq.operating_points),
        (true, true, 5, 1)
    );
    assert_eq!((seq.max_width, seq.max_height, seq.color.bit_depth), (100, 50, 8));
}

#[test]
fn every_cut_of_a_header_is_an_error_or_a_header_never_a_panic() {
    let data = header(0, &[(0, 12, true), (0, 4, false)], true, (3840, 2160), plain_color);
    for cut in 0..data.len() {
        let _ = parse_sequence_header(&data[..cut]);
    }
    assert!(parse_sequence_header(&data).is_ok());
    assert!(matches!(
        parse_sequence_header(&Bits::default().put(5, 3).put(0, 5).done()),
        Err(VideoError::Unsupported(_))
    ));
    assert!(matches!(
        parse_sequence_header(&Bits::default().put(0, 3).put(0, 1).put(1, 1).done()),
        Err(VideoError::Invalid(_))
    ));
}

/// The core decides what an AV1 reader is sent from `seq_profile` alone and
/// cannot depend on this crate: its short reader is held to the full parser.
#[test]
fn the_core_reads_the_same_profile_as_this_parser() {
    use oxrtc_core::video_receiver::av1_profile;
    let colour: [fn(Bits) -> Bits; 3] = [
        plain_color,
        |b| b.put(0, 1).put(0, 1).put(0, 1).put(0, 1),
        |b| b.put(1, 1).put(1, 1).put(0, 1).put(0, 1).put(0, 1).put(1, 1).put(0, 1).put(0, 1),
    ];
    for (profile, colour) in (0u8..).zip(colour) {
        let payload = header(profile, &[(0, 8, false)], false, (640, 360), colour);
        let parsed = parse_sequence_header(&payload).expect("header").profile;
        let sized = [&[0x0A, u8::try_from(payload.len()).expect("short")][..], &payload].concat();
        let unsized_obu = [&[0x08][..], &payload].concat();
        assert_eq!(av1_profile(&sized), Some(parsed));
        assert_eq!(av1_profile(&unsized_obu), Some(parsed));
    }
    let reference = parse_sequence_header(obu::read_obu(&MEDIAMTX_OBU, 0).expect("obu").payload).expect("header");
    assert_eq!(av1_profile(&MEDIAMTX_OBU), Some(reference.profile));
}
