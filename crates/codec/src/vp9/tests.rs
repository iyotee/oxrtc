use super::*;
use crate::webvideo::testbits::Bits;

/// `frame_marker`, profile, `show_existing_frame` 0.
fn start(profile: u8) -> Bits {
    let b = Bits::default().put(2, 2).put(u64::from(profile & 1), 1).put(u64::from(profile >> 1), 1);
    if profile == 3 { b.put(0, 1).put(0, 1) } else { b.put(0, 1) }
}

fn sync(b: Bits) -> Bits {
    b.put(0x49, 8).put(0x83, 8).put(0x42, 8)
}

/// A key frame: shown, `error_resilient_mode` 0, with this colour space and size.
fn key(profile: u8, bit_depth: u8, color_space: u8, range: bool, sub: (bool, bool), w: u32, h: u32) -> Vec<u8> {
    let mut b = start(profile).put(0, 1).put(1, 1).put(0, 1); // frame_type KEY, show_frame, error_resilient
    b = sync(b);
    if profile >= 2 {
        b = b.put(u64::from(bit_depth == 12), 1);
    }
    b = b.put(u64::from(color_space), 3);
    if color_space == 7 {
        b = b.put(0, 1); // reserved_zero (profile 1 or 3)
    } else {
        b = b.put(u64::from(range), 1);
        if profile % 2 == 1 {
            b = b.put(u64::from(sub.0), 1).put(u64::from(sub.1), 1).put(0, 1);
        }
    }
    b.put(u64::from(w - 1), 16).put(u64::from(h - 1), 16).put(0, 1).put(0, 7).done()
}

#[test]
fn a_profile_zero_key_frame_gives_its_size_and_colour() {
    let h = parse_header(&key(0, 8, 2, false, (true, true), 640, 360)).expect("header");
    assert!(h.key_frame && h.show_frame && !h.show_existing_frame && !h.intra_only);
    assert_eq!((h.profile, h.refresh_frame_flags, h.size), (0, 0xFF, Some((640, 360))));
    let c = h.color.expect("colour");
    assert_eq!((c.bit_depth, c.color_space, c.full_range, c.subsampling_x, c.subsampling_y), (8, 2, false, true, true));
    let config = h.config().expect("config");
    assert_eq!(config.params(), CodecParams::vp9(0, 8, Subsampling::Yuv420, 640, 360));
    assert_eq!(config.codec_string(25), "vp09.00.21.08");
}

#[test]
fn profile_two_reads_ten_and_twelve_bits() {
    for (depth, text) in [(10u8, "vp09.02.21.10"), (12, "vp09.02.21.12")] {
        let h = parse_header(&key(2, depth, 5, true, (true, true), 640, 360)).expect("header");
        let c = h.config().expect("config");
        assert_eq!((c.color.bit_depth, c.color.full_range), (depth, true));
        assert_eq!(c.codec_string(25), text);
        let vpcc = c.vpcc(25).expect("vpcC");
        assert_eq!((vpcc.profile, vpcc.bit_depth, vpcc.colour_primaries, vpcc.matrix_coefficients), (2, depth, 9, 9));
        assert_eq!(vpcc.transfer_characteristics, if depth == 12 { 15 } else { 14 });
    }
}

#[test]
fn profile_one_and_three_read_the_subsampling_and_rgb() {
    for (profile, depth, sub, expect) in [
        (1u8, 8u8, (false, false), Subsampling::Yuv444),
        (1, 8, (true, false), Subsampling::Yuv422),
        (1, 8, (false, true), Subsampling::Yuv440),
        (3, 10, (false, false), Subsampling::Yuv444),
    ] {
        let h = parse_header(&key(profile, depth, 1, false, sub, 320, 180)).expect("header");
        assert_eq!(h.config().expect("config").subsampling(), expect, "profile {profile}");
        assert!(h.config().expect("config").params().is_ok());
    }
    let rgb = parse_header(&key(1, 8, 7, false, (false, false), 320, 180)).expect("rgb");
    let c = rgb.color.expect("colour");
    assert_eq!((c.full_range, c.subsampling_x, c.subsampling_y), (true, false, false));
}

#[test]
fn what_the_vpcc_cannot_say_is_refused() {
    let h = parse_header(&key(1, 8, 1, false, (false, true), 320, 180)).expect("header");
    assert!(matches!(h.config().expect("config").vpcc(25), Err(VideoError::Unsupported(_))));
}

#[test]
fn the_vpcc_of_a_profile_zero_clip_has_the_references_layout() {
    let h = parse_header(&key(0, 8, 0, false, (true, true), 640, 360)).expect("header");
    let boxed = h.config().expect("config").vpcc(25).expect("vpcC").to_box().expect("box");
    // size 20, "vpcC", version 1, flags 0, profile 0, level 21, 8-bit 4:2:0 colocated, limited range, 2 2 2, no init data.
    assert_eq!(boxed, [0, 0, 0, 20, b'v', b'p', b'c', b'C', 1, 0, 0, 0, 0, 21, 0x82, 2, 2, 2, 0, 0]);
}

#[test]
fn an_intra_only_frame_of_profile_zero_is_eight_bit_420() {
    // frame_type 1 (not key), show_frame 0, error_resilient 0, intra_only 1, reset_frame_context 0.
    let b = sync(start(0).put(1, 1).put(0, 1).put(0, 1).put(1, 1).put(0, 2));
    let data = b.put(0x0F, 8).put(639, 16).put(359, 16).put(0, 8).done();
    let h = parse_header(&data).expect("header");
    assert!(h.intra_only && !h.key_frame && !h.show_frame);
    assert_eq!((h.refresh_frame_flags, h.size), (0x0F, Some((640, 360))));
    let c = h.color.expect("colour");
    assert_eq!((c.bit_depth, c.color_space, c.subsampling_x, c.subsampling_y), (8, CS_BT_601, true, true));
}

#[test]
fn an_intra_only_frame_of_profile_two_spells_its_colour() {
    // error_resilient 1: no reset_frame_context.
    let b = sync(start(2).put(1, 1).put(0, 1).put(1, 1).put(1, 1));
    let data = b.put(1, 1).put(2, 3).put(0, 1).put(0x01, 8).put(99, 16).put(49, 16).put(0, 8).done();
    let h = parse_header(&data).expect("header");
    let c = h.color.expect("colour");
    assert_eq!((c.bit_depth, c.color_space, h.size), (12, 2, Some((100, 50))));
}

/// An inter frame: three references (slots 0, 1, 2), then the size.
fn inter(refresh: u8, found: Option<usize>, size: (u32, u32)) -> Vec<u8> {
    let mut b = start(0).put(1, 1).put(1, 1).put(0, 1).put(0, 2).put(u64::from(refresh), 8);
    for slot in 0..3u64 {
        b = b.put(slot, 3).put(0, 1);
    }
    match found {
        Some(i) => {
            for _ in 0..i {
                b = b.put(0, 1);
            }
            b = b.put(1, 1);
        }
        None => b = b.put(0, 3).put(u64::from(size.0 - 1), 16).put(u64::from(size.1 - 1), 16),
    }
    b.put(0, 8).done()
}

#[test]
fn an_inter_frame_names_its_references_and_a_size_or_a_slot() {
    let spelled = parse_header(&inter(0x01, None, (1280, 720))).expect("header");
    assert_eq!(
        (spelled.size, spelled.size_from_slot, spelled.ref_frame_idx),
        (Some((1280, 720)), None, Some([0, 1, 2]))
    );
    assert_eq!(spelled.refresh_frame_flags, 1);
    let taken = parse_header(&inter(0x01, Some(1), (0, 1))).expect("header");
    assert_eq!((taken.size, taken.size_from_slot), (None, Some(1)));
    assert!(!taken.key_frame && taken.show_frame);
}

#[test]
fn show_existing_frame_is_a_slot_number_and_nothing_else() {
    let data = Bits::default().put(2, 2).put(0, 2).put(1, 1).put(5, 3).done();
    let h = parse_header(&data).expect("header");
    assert!(h.show_existing_frame && h.show_frame && !h.key_frame);
    assert_eq!((h.frame_to_show_map_idx, h.refresh_frame_flags, h.size), (5, 0, None));
}

#[test]
fn the_tracker_gives_an_inter_frame_the_size_of_the_slot_it_names() {
    let mut t = Tracker::new();
    assert_eq!(t.push_frame(&inter(1, Some(0), (0, 1))).expect("frame").size, None, "no key frame seen yet");
    let first = t.push_frame(&key(0, 8, 2, false, (true, true), 640, 360)).expect("key");
    assert_eq!(first.size, Some((640, 360)));
    assert_eq!(t.push_frame(&inter(0x02, Some(2), (0, 1))).expect("frame").size, Some((640, 360)));
    // A frame that refreshes slot 1 with a new size.
    assert_eq!(t.push_frame(&inter(0x02, None, (320, 180))).expect("frame").size, Some((320, 180)));
    assert_eq!(t.push_frame(&inter(0x00, Some(1), (0, 1))).expect("frame").size, Some((320, 180)));
    assert_eq!(t.push_frame(&inter(0x00, Some(0), (0, 1))).expect("frame").size, Some((640, 360)));
    assert_eq!(t.color().map(|c| c.color_space), Some(2));
}

#[test]
fn a_packet_is_classified_by_its_first_frame() {
    let mut t = Tracker::new();
    let packet = t.push_packet(&key(0, 8, 2, false, (true, true), 640, 360)).expect("packet");
    assert!(packet.is_key_frame());
    assert_eq!((packet.shown(), packet.index_len, packet.config().map(|c| c.width)), (1, 0, Some(640)));
    let delta = inter(1, Some(0), (0, 1));
    let super_packet = superframe::build(&[&delta, &delta]).expect("superframe");
    let packet = t.push_packet(&super_packet).expect("packet");
    assert_eq!((packet.frames.len(), packet.is_key_frame(), packet.shown()), (2, false, 2));
    assert!(packet.index_len > 0);
    assert!(t.push_packet(&[]).is_err());
}

#[test]
fn the_values_the_standard_forbids_are_refused() {
    let good = key(0, 8, 2, false, (true, true), 64, 64);
    let mut bad = good.clone();
    bad[0] &= 0x3F; // frame_marker 0
    assert!(matches!(parse_header(&bad), Err(VideoError::Invalid(_))));
    let mut bad = good.clone();
    bad[1] ^= 0xFF; // inside the sync code
    assert!(matches!(parse_header(&bad), Err(VideoError::Invalid(_))));
    let rgb0 = key(0, 8, 7, false, (false, false), 64, 64);
    assert!(matches!(parse_header(&rgb0), Err(VideoError::Invalid(_))), "RGB in profile 0");
    let sub420 = key(1, 8, 1, false, (true, true), 64, 64);
    assert!(matches!(parse_header(&sub420), Err(VideoError::Invalid(_))), "4:2:0 in profile 1");
    // Profile 3 whose reserved bit is set: marker 2, profile bits 1 1, reserved_zero 1.
    let p3 = Bits::default().put(2, 2).put(1, 1).put(1, 1).put(1, 1).put(0, 8).done();
    assert!(matches!(parse_header(&p3), Err(VideoError::Unsupported(_))), "profile above 3");
}

#[test]
fn every_cut_of_every_header_is_an_error_or_a_header_never_a_panic() {
    let headers = [
        key(0, 8, 2, false, (true, true), 640, 360),
        key(3, 12, 5, true, (false, false), 640, 360),
        inter(3, None, (320, 180)),
        inter(3, Some(2), (0, 1)),
    ];
    for header in headers {
        for cut in 0..header.len() {
            let _ = parse_header(&header[..cut]);
        }
        assert!(parse_header(&header).is_ok());
    }
    assert_eq!(parse_header(&[]), Err(VideoError::Truncated));
}

#[test]
fn the_colour_codes_of_each_colour_space() {
    assert_eq!(cicp(0, 8), (2, 2, 2));
    assert_eq!(cicp(1, 8), (5, 6, 5));
    assert_eq!(cicp(2, 8), (1, 1, 1));
    assert_eq!(cicp(3, 8), (6, 6, 6));
    assert_eq!(cicp(4, 8), (7, 7, 7));
    assert_eq!(cicp(5, 10), (9, 14, 9));
    assert_eq!(cicp(5, 12), (9, 15, 9));
    assert_eq!(cicp(7, 8), (1, 13, 0));
    assert_eq!(cicp(6, 8), (2, 2, 2));
}
