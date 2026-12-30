use bytes::Bytes;

use super::*;
use crate::codec_params::Subsampling;

fn vp9(profile: u8) -> TrackInfo {
    let mut track = TrackInfo::video(Codec::Vp9);
    track.params = CodecParams::Vp9 {
        profile,
        bit_depth: if profile >= 2 { 10 } else { 8 },
        subsampling: Subsampling::Yuv420,
        width: 1280,
        height: 720,
    };
    track
}

fn av1(obu: &[u8]) -> TrackInfo {
    let mut track = TrackInfo::video(Codec::Av1);
    track.params = CodecParams::Av1 { sequence_header: Bytes::copy_from_slice(obu) };
    track
}

#[test]
fn vp9_is_held_to_the_listed_profiles_and_an_empty_list_takes_every_one() {
    let mut receivers = VideoReceivers::default();
    assert_eq!(receivers.refused(&[vp9(2)]), None, "nothing said");
    receivers.add_vp9(0);
    receivers.add_vp9(0);
    assert_eq!(receivers.vp9, vec![0]);
    assert_eq!(receivers.refused(&[vp9(0)]), None);
    assert_eq!(receivers.refused(&[vp9(2)]), Some(Codec::Vp9));
    receivers.add_vp9(2);
    assert_eq!(receivers.refused(&[vp9(2)]), None);
}

#[test]
fn an_av1_profile_is_read_past_the_extension_byte_and_the_size() {
    // OBU_SEQUENCE_HEADER (type 1) with a size field: 0x0A, size, payload.
    assert_eq!(av1_profile(&[0x0A, 0x02, 0x00, 0x00]), Some(0));
    assert_eq!(av1_profile(&[0x0A, 0x02, 0x20, 0x00]), Some(1));
    assert_eq!(av1_profile(&[0x0A, 0x80, 0x01, 0x40]), Some(2), "a two-byte leb128");
    assert_eq!(av1_profile(&[0x08, 0x20]), Some(1), "no size field");
    assert_eq!(av1_profile(&[0x0E, 0x00, 0x01, 0x40]), Some(2), "extension byte and size");
    for short in [&[][..], &[0x0A], &[0x0A, 0x01], &[0x0A, 0x80, 0x80]] {
        assert_eq!(av1_profile(short), None, "{short:?}");
    }
    let mut receivers = VideoReceivers::default();
    receivers.add_av1(0);
    assert_eq!(receivers.refused(&[av1(&[0x0A, 0x02, 0x00, 0x00])]), None);
    assert_eq!(receivers.refused(&[av1(&[0x0A, 0x02, 0x20, 0x00])]), Some(Codec::Av1));
}

#[test]
fn an_mse_codec_string_names_its_profile_and_anything_else_says_nothing() {
    let mut receivers = VideoReceivers::default();
    for name in ["vp09.02.10.10", "av01.1.08M.08", "vp9", "vp09", "vp09.x", "avc1.640028", "av01.999"] {
        receivers.add_codec_string(name);
    }
    assert_eq!((receivers.vp9, receivers.av1), (vec![2], vec![1]));
}

#[test]
fn a_list_is_bounded() {
    let mut receivers = VideoReceivers::default();
    (0..40).for_each(|profile| receivers.add_vp9(profile));
    assert_eq!(receivers.vp9.len(), MAX_PROFILES);
}

#[test]
fn h265_keeps_its_own_rule_and_other_codecs_are_taken_on_the_codec() {
    let receivers = VideoReceivers::default();
    assert_eq!(receivers.refused(&[TrackInfo::video(Codec::H265)]), None, "no SPS yet: on trust");
    for codec in [Codec::H264, Codec::Vp8, Codec::Jpeg, Codec::Mpeg4Video] {
        assert_eq!(receivers.refused(&[TrackInfo::video(codec)]), None, "{codec:?}");
    }
}
