use bytes::Bytes;

use super::*;
use crate::paths_json::CodecProps;

fn hex(text: &str) -> Bytes {
    Bytes::from(
        (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect::<Vec<u8>>(),
    )
}

fn json(track: &TrackInfo) -> serde_json::Value {
    serde_json::to_value(super::track(track)).unwrap()
}

fn h264(sps: &str) -> TrackInfo {
    TrackInfo::video(Codec::H264)
        .with_params(CodecParams::H264 { sps: hex(sps), pps: Bytes::from_static(&[0x68, 0xce, 0x3c, 0x80]) })
}

#[test]
fn an_h264_track_has_the_size_profile_and_level_of_its_sps_in_mediamtxs_words() {
    let main = json(&h264("674d4028eca03c0113f2e022000003000200000300641e30632c"));
    assert_eq!(
        main,
        serde_json::json!({"codec": "H264", "codecProps": {"width": 1920, "height": 1080, "profile": "Main", "level": "4"}})
    );
    // profile_idc 66 is `Baseline` whatever the constraint flags say, and level_idc 13 is 1.3.
    let small = json(&h264("6742c00dd90141fb011000000300100000030320f142a480"));
    assert_eq!(
        small["codecProps"],
        serde_json::json!({"width": 320, "height": 240, "profile": "Baseline", "level": "1.3"})
    );
}

#[test]
fn an_h264_track_whose_sps_has_not_come_has_zeros_and_empty_words_not_null() {
    let none = json(&TrackInfo::video(Codec::H264));
    assert_eq!(none["codecProps"], serde_json::json!({"width": 0, "height": 0, "profile": "", "level": ""}));
    let junk = json(&h264("6742"));
    assert_eq!(junk["codecProps"]["width"], 0, "{junk}");
}

#[test]
fn the_level_and_profile_words_follow_mediamtx_even_where_they_are_odd() {
    assert_eq!(h264_level(30), "3");
    assert_eq!(h264_level(31), "3.1");
    assert_eq!(h264_level(42), "4.2");
    assert_eq!(h264_level(9), "0.9", "MediaMTX has no 1b: its level_idc 9 is 0.9");
    assert_eq!(h264_profile(44), "44", "no name for CAVLC 4:4:4 Intra: the number");
    assert_eq!(h264_profile(244), "High 4:4:4 Predictive");
    assert_eq!(h265_level(120), "4");
    assert_eq!(h265_level(123), "4.1");
    assert_eq!(h265_level(93), "3.1");
    assert_eq!(h265_level(63), "2.1");
    assert_eq!(h265_profile(2), "Main 10");
    assert_eq!(h265_profile(99), "99");
}

#[test]
fn an_h265_track_reads_its_sps() {
    let main = TrackInfo::video(Codec::H265).with_params(CodecParams::H265 {
        vps: Bytes::from_static(&[0x40, 0x01]),
        sps: hex("420101016000000300900000030000030078a003c08010e596566924caf0168080000003008000000c84"),
        pps: Bytes::from_static(&[0x44, 0x01]),
    });
    assert_eq!(
        json(&main)["codecProps"],
        serde_json::json!({"width": 1920, "height": 1080, "profile": "Main", "level": "4"})
    );
    let ten = TrackInfo::video(Codec::H265).with_params(CodecParams::H265 {
        vps: Bytes::from_static(&[0x40, 0x01]),
        sps: hex("42010102200000030090000003000003003fa005020169365959a4932bc05a020000030002000003003210"),
        pps: Bytes::from_static(&[0x44, 0x01]),
    });
    assert_eq!(
        json(&ten)["codecProps"],
        serde_json::json!({"width": 640, "height": 360, "profile": "Main 10", "level": "2.1"})
    );
}

#[test]
fn sound_codecs_carry_their_rate_and_channels_with_mediamtxs_key_names() {
    assert_eq!(
        json(&TrackInfo::audio(Codec::Aac, 44_100, 2)),
        serde_json::json!({"codec": "MPEG-4 Audio", "codecProps": {"sampleRate": 44100, "channelCount": 2}})
    );
    assert_eq!(
        json(&TrackInfo::audio(Codec::Opus, 48_000, 2)),
        serde_json::json!({"codec": "Opus", "codecProps": {"channelCount": 2}})
    );
    assert_eq!(
        json(&TrackInfo::audio(Codec::Pcma, 8_000, 1)),
        serde_json::json!({"codec": "G711", "codecProps": {"muLaw": false, "sampleRate": 8000, "channelCount": 1}})
    );
    assert_eq!(json(&TrackInfo::audio(Codec::Pcmu, 8_000, 1))["codecProps"]["muLaw"], true);
    assert_eq!(
        json(&TrackInfo::audio(Codec::L16, 44_100, 2)),
        serde_json::json!({"codec": "LPCM", "codecProps": {"bitDepth": 16, "sampleRate": 44100, "channelCount": 2}})
    );
    assert_eq!(json(&TrackInfo::audio(Codec::L24, 48_000, 2))["codecProps"]["bitDepth"], 24);
    assert_eq!(json(&TrackInfo::audio(Codec::Ac3, 48_000, 6))["codecProps"]["channelCount"], 6);
}

#[test]
fn a_codec_mediamtx_shows_nothing_of_has_null_props() {
    assert_eq!(json(&TrackInfo::video(Codec::Jpeg)), serde_json::json!({"codec": "M-JPEG", "codecProps": null}));
    for codec in [Codec::Vp8, Codec::G722, Codec::Flac, Codec::MpegAudio, Codec::Mpeg4Video] {
        assert!(super::track(&TrackInfo::audio(codec, 8_000, 1)).codec_props.is_none(), "{codec:?}");
    }
}

#[test]
fn vp9_and_av1_carry_their_profile_and_a_zero_size() {
    let vp9 = TrackInfo::video(Codec::Vp9).with_params(CodecParams::Vp9 {
        profile: 2,
        bit_depth: 10,
        subsampling: oxrtc_core::Subsampling::Yuv420,
        width: 640,
        height: 360,
    });
    assert_eq!(json(&vp9)["codecProps"], serde_json::json!({"profile": 2}));
    assert_eq!(json(&TrackInfo::video(Codec::Vp9))["codecProps"], serde_json::json!({"profile": 0}));
    assert_eq!(
        json(&TrackInfo::video(Codec::Av1))["codecProps"],
        serde_json::json!({"width": 0, "height": 0, "profile": 0, "level": 0, "tier": 0})
    );
}

/// A sequence header OBU (header byte and size, then the fields given as `(value, bits)`).
fn obu(fields: &[(u32, usize)]) -> Vec<u8> {
    let mut bits = String::new();
    for (value, width) in fields {
        bits.push_str(&format!("{value:0width$b}"));
    }
    while !bits.len().is_multiple_of(8) {
        bits.push('0');
    }
    let body: Vec<u8> = (0..bits.len()).step_by(8).map(|i| u8::from_str_radix(&bits[i..i + 8], 2).unwrap()).collect();
    let mut out = vec![0x0a, u8::try_from(body.len()).unwrap()];
    out.extend(body);
    out
}

#[test]
fn an_av1_sequence_header_gives_profile_level_and_tier() {
    // seq_profile 1, still 0, reduced 0, timing 0, display delay 0, one operating
    // point: idc 0, seq_level_idx 8 (4.0), seq_tier 1.
    let full = obu(&[(1, 3), (0, 1), (0, 1), (0, 1), (0, 1), (0, 5), (0, 12), (8, 5), (1, 1)]);
    assert_eq!(av1(&full), Av1Props { width: 0, height: 0, profile: 1, level: 8, tier: 1 });
    // A level of 7 or less has no tier bit.
    let low = obu(&[(0, 3), (0, 1), (0, 1), (0, 1), (0, 1), (0, 5), (0, 12), (5, 5)]);
    assert_eq!(av1(&low), Av1Props { width: 0, height: 0, profile: 0, level: 5, tier: 0 });
    // A reduced still-picture header carries the level alone.
    let reduced = obu(&[(2, 3), (1, 1), (1, 1), (9, 5)]);
    assert_eq!(av1(&reduced), Av1Props { width: 0, height: 0, profile: 2, level: 9, tier: 0 });
    // Timing information is not read: zeros, as a header too short is.
    let timed = obu(&[(1, 3), (0, 1), (0, 1), (1, 1), (0, 40)]);
    assert_eq!(av1(&timed).level, 0);
    assert_eq!(av1(&[]), Av1Props { width: 0, height: 0, profile: 0, level: 0, tier: 0 });
    assert_eq!(av1(&[0x0a]).level, 0);
    assert_eq!(av1(&[0x0a, 0x80]).level, 0, "an unterminated size");
}

#[test]
fn every_codec_has_a_label_and_only_the_passed_through_ones_are_generic() {
    for codec in Codec::ALL {
        let generic = label(codec) == "Generic";
        let passed = matches!(codec, Codec::PassVideo | Codec::PassAudio | Codec::PassData);
        assert_eq!(generic, passed, "{codec:?} is labelled {:?}", label(codec));
    }
}

#[test]
fn props_serialize_to_exactly_the_keys_of_their_variant() {
    let props = CodecProps::G711(G711Props { mu_law: true, sample_rate: 8000, channel_count: 1 });
    assert_eq!(serde_json::to_string(&props).unwrap(), r#"{"muLaw":true,"sampleRate":8000,"channelCount":1}"#);
}
