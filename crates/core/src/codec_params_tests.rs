use bytes::Bytes;

use super::*;

fn refused(result: Result<CodecParams, ParamsError>) -> bool {
    result.is_err()
}

#[test]
fn vp8_and_the_size_bounds() {
    assert!(CodecParams::vp8(640, 480).is_ok());
    assert!(CodecParams::vp8(65_536, 65_536).is_ok(), "VP9's 16 bits plus one is the ceiling");
    for (w, h) in [(0, 480), (640, 0), (65_537, 480), (640, 65_537), (u32::MAX, 1)] {
        assert!(refused(CodecParams::vp8(w, h)), "{w}x{h}");
    }
}

#[test]
fn vp9_profiles_follow_the_specification() {
    use Subsampling::*;
    let ok = [
        (0, 8, Yuv420),
        (1, 8, Yuv422),
        (1, 8, Yuv440),
        (1, 8, Yuv444),
        (2, 10, Yuv420),
        (2, 12, Yuv420),
        (3, 10, Yuv444),
        (3, 12, Yuv422),
    ];
    for (profile, depth, chroma) in ok {
        assert!(
            CodecParams::vp9(profile, depth, chroma, 1280, 720).is_ok(),
            "profile {profile} {depth} bit {chroma:?}"
        );
    }
    let nonsense = [
        (0, 10, Yuv420),
        (0, 8, Yuv444),
        (1, 8, Yuv420),
        (1, 10, Yuv444),
        (2, 8, Yuv420),
        (2, 10, Yuv444),
        (3, 10, Yuv420),
        (4, 8, Yuv420),
        (0, 9, Yuv420),
        (0, 0, Yuv420),
        (255, 8, Yuv420),
    ];
    for (profile, depth, chroma) in nonsense {
        assert!(
            refused(CodecParams::vp9(profile, depth, chroma, 1280, 720)),
            "profile {profile} {depth} bit {chroma:?}"
        );
    }
    assert!(refused(CodecParams::vp9(0, 8, Yuv420, 0, 720)));
}

#[test]
fn av1_wants_a_sequence_header_obu() {
    // obu_type 1, has_size_field 1: 0x0A, then the size and a few bytes of payload.
    assert!(CodecParams::av1(Bytes::from_static(&[0x0A, 0x0B, 0, 0, 0, 0x24, 0xCF, 0x7F, 0x0D, 0, 0, 0])).is_ok());
    assert!(refused(CodecParams::av1(Bytes::new())), "empty");
    assert!(refused(CodecParams::av1(Bytes::from_static(&[0x12, 0x00]))), "a temporal delimiter is OBU type 2");
    assert!(refused(CodecParams::av1(Bytes::from_static(&[0x8A, 0x00]))), "the forbidden bit");
    assert!(refused(CodecParams::av1(Bytes::from(vec![0x0A; 1025]))), "longer than the bound");
    assert!(CodecParams::av1(Bytes::from(vec![0x0A; 1024])).is_ok(), "exactly the bound");
}

#[test]
fn mpeg_video_configurations_start_with_a_start_code() {
    assert!(CodecParams::mpeg4_video(Bytes::from_static(&[0, 0, 1, 0xB0, 0x01, 0, 0, 1, 0xB5])).is_ok());
    assert!(refused(CodecParams::mpeg4_video(Bytes::from_static(&[0xB0, 0x01]))));
    assert!(refused(CodecParams::mpeg4_video(Bytes::new())));
    assert!(CodecParams::mpeg12_video(Bytes::from_static(&[0, 0, 1, 0xB3, 0x2D, 0, 0x1E]), true).is_ok());
    assert!(CodecParams::mpeg12_video(Bytes::from_static(&[0, 0, 1, 0xB3, 0x2D, 0, 0x1E]), false).is_ok());
    assert!(refused(CodecParams::mpeg12_video(Bytes::from_static(&[0, 0, 1, 0xB0, 0x2D]), false)), "MPEG-4's code");
    assert!(refused(CodecParams::mpeg12_video(Bytes::new(), false)));
}

#[test]
fn g726_is_two_to_five_bits() {
    for bits in 2..=5 {
        assert!(CodecParams::g726(bits, G726Packing::Aal2).is_ok(), "{bits}");
        assert!(CodecParams::g726(bits, G726Packing::Rfc3551).is_ok(), "{bits}");
    }
    for bits in [0, 1, 6, 8, 255] {
        assert!(refused(CodecParams::g726(bits, G726Packing::Aal2)), "{bits}");
    }
}

#[test]
fn mpeg_audio_rates_belong_to_their_version() {
    for rate in [32_000, 44_100, 48_000] {
        assert!(CodecParams::mpeg_audio(3, false, rate).is_ok(), "MPEG-1 {rate}");
        assert!(refused(CodecParams::mpeg_audio(3, true, rate)), "MPEG-2 {rate}");
    }
    for rate in [16_000, 22_050, 24_000, 8_000, 11_025, 12_000] {
        assert!(CodecParams::mpeg_audio(3, true, rate).is_ok(), "MPEG-2 {rate}");
        assert!(refused(CodecParams::mpeg_audio(3, false, rate)), "MPEG-1 {rate}");
    }
    for layer in [1, 2, 3] {
        assert!(CodecParams::mpeg_audio(layer, false, 44_100).is_ok());
    }
    for layer in [0, 4, 255] {
        assert!(refused(CodecParams::mpeg_audio(layer, false, 44_100)), "layer {layer}");
    }
}

#[test]
fn ac3_fields_stay_in_their_bit_widths() {
    assert!(CodecParams::ac3(1, 8, 0, 7, true, 18).is_ok());
    assert!(CodecParams::ac3(0, 6, 0, 2, false, 0).is_ok());
    let nonsense = [(3, 8, 0, 7, 18), (0, 9, 0, 7, 18), (0, 8, 8, 7, 18), (0, 8, 0, 8, 18), (0, 8, 0, 7, 19)];
    for (fscod, bsid, bsmod, acmod, rate) in nonsense {
        assert!(
            refused(CodecParams::ac3(fscod, bsid, bsmod, acmod, false, rate)),
            "{fscod} {bsid} {bsmod} {acmod} {rate}"
        );
    }
}

#[test]
fn eac3_substream_entries_must_add_up() {
    // data_rate 768 (0x0300 << 3 | 0), one independent substream (num_ind_sub 0), no dependents.
    let one = [0x60, 0x00, 0x10, 0x3A, 0x00];
    assert!(CodecParams::eac3(Bytes::copy_from_slice(&one)).is_ok());
    // A dependent substream adds a fourth byte to the entry.
    let dependent = [0x60, 0x00, 0x10, 0x3A, 0x02, 0x01];
    assert!(CodecParams::eac3(Bytes::copy_from_slice(&dependent)).is_ok());
    // Two independent substreams.
    let two = [0x60, 0x01, 0x10, 0x3A, 0x00, 0x10, 0x3A, 0x00];
    assert!(CodecParams::eac3(Bytes::copy_from_slice(&two)).is_ok());
    assert!(refused(CodecParams::eac3(Bytes::new())));
    assert!(refused(CodecParams::eac3(Bytes::copy_from_slice(&one[..4]))), "truncated");
    assert!(refused(CodecParams::eac3(Bytes::copy_from_slice(&[0x60, 0x01, 0x10, 0x3A, 0x00]))), "one entry short");
    let mut long = one.to_vec();
    long.push(0);
    assert!(refused(CodecParams::eac3(Bytes::from(long))), "trailing bytes");
    assert!(refused(CodecParams::eac3(Bytes::from(vec![0; 65]))), "longer than the bound");
}

fn streaminfo(min_block: u16, max_block: u16, rate: u32) -> [u8; 34] {
    let mut info = [0u8; 34];
    info[..2].copy_from_slice(&min_block.to_be_bytes());
    info[2..4].copy_from_slice(&max_block.to_be_bytes());
    info[10] = (rate >> 12) as u8;
    info[11] = (rate >> 4) as u8;
    info[12] = ((rate & 0x0F) as u8) << 4;
    info
}

#[test]
fn flac_streaminfo_needs_a_rate_and_ordered_blocks() {
    assert!(CodecParams::flac(streaminfo(4096, 4096, 44_100)).is_ok());
    assert!(CodecParams::flac(streaminfo(16, 65_535, 1)).is_ok());
    assert!(CodecParams::flac(streaminfo(4096, 4096, 655_350)).is_ok(), "the 20-bit ceiling");
    assert!(refused(CodecParams::flac(streaminfo(4096, 4096, 0))), "no sample rate");
    assert!(refused(CodecParams::flac(streaminfo(4096, 1024, 44_100))), "blocks out of order");
    assert!(refused(CodecParams::flac([0; 34])));
}

#[test]
fn pass_through_keeps_the_declaration_verbatim_and_bounded() {
    let params = CodecParams::pass("X-OXRTC-TEST", "mode=1; x=2", 96).unwrap();
    assert_eq!(
        params,
        CodecParams::Pass { encoding: "X-OXRTC-TEST".into(), fmtp: "mode=1; x=2".into(), payload_type: 96 }
    );
    assert!(CodecParams::pass("speex", "", 97).is_ok(), "no fmtp");
    assert!(CodecParams::pass(&"e".repeat(64), "", 96).is_ok());
    assert!(refused(CodecParams::pass(&"e".repeat(65), "", 96)), "encoding over 64 bytes");
    assert!(CodecParams::pass("speex", &"f".repeat(1024), 96).is_ok());
    assert!(refused(CodecParams::pass("speex", &"f".repeat(1025), 96)), "fmtp over 1 KiB");
    assert!(refused(CodecParams::pass("", "", 96)));
    assert!(refused(CodecParams::pass("a/b", "", 96)), "a slash would add a field to the rtpmap");
    assert!(refused(CodecParams::pass("a b", "", 96)));
    assert!(refused(CodecParams::pass("speex", "a=1\r\na=injected:1", 96)), "a line break would inject an SDP line");
    assert!(refused(CodecParams::pass("speex", "a\0b", 96)));
    assert!(refused(CodecParams::pass("speex", "", 128)), "payload types are seven bits");
}

#[test]
fn params_fit_only_their_codec() {
    let cases: Vec<(CodecParams, Codec)> = vec![
        (CodecParams::vp8(8, 8).unwrap(), Codec::Vp8),
        (CodecParams::vp9(0, 8, Subsampling::Yuv420, 8, 8).unwrap(), Codec::Vp9),
        (CodecParams::av1(Bytes::from_static(&[0x0A, 0])).unwrap(), Codec::Av1),
        (CodecParams::mpeg4_video(Bytes::from_static(&[0, 0, 1])).unwrap(), Codec::Mpeg4Video),
        (CodecParams::mpeg12_video(Bytes::from_static(&[0, 0, 1, 0xB3]), false).unwrap(), Codec::Mpeg12Video),
        (CodecParams::g726(4, G726Packing::Aal2).unwrap(), Codec::G726),
        (CodecParams::mpeg_audio(3, false, 44_100).unwrap(), Codec::MpegAudio),
        (CodecParams::ac3(0, 8, 0, 2, false, 10).unwrap(), Codec::Ac3),
        (CodecParams::eac3(Bytes::from_static(&[0x60, 0, 0x10, 0x3A, 0])).unwrap(), Codec::Eac3),
        (CodecParams::flac(streaminfo(4096, 4096, 48_000)).unwrap(), Codec::Flac),
        (CodecParams::Aac { config: Bytes::from_static(&[0x12, 0x10]) }, Codec::Aac),
        (CodecParams::H264 { sps: Bytes::new(), pps: Bytes::new() }, Codec::H264),
        (CodecParams::H265 { vps: Bytes::new(), sps: Bytes::new(), pps: Bytes::new() }, Codec::H265),
    ];
    for (params, own) in &cases {
        for codec in Codec::ALL {
            assert_eq!(params.fits(codec), codec == *own, "{params:?} on {codec:?}");
        }
        assert!(CodecParams::None.fits(*own), "nothing announced fits anything");
    }
    let pass = CodecParams::pass("speex", "", 97).unwrap();
    for codec in Codec::ALL {
        assert_eq!(pass.fits(codec), codec.is_pass_through(), "{codec:?}");
    }
}

#[test]
fn a_value_built_by_hand_is_checked_by_validate_too() {
    assert!(
        CodecParams::Vp9 { profile: 7, bit_depth: 8, subsampling: Subsampling::Yuv420, width: 1, height: 1 }
            .validate()
            .is_err()
    );
    assert!(CodecParams::G726 { bits: 9, packing: G726Packing::Aal2 }.validate().is_err());
    assert_eq!(CodecParams::None.validate(), Ok(()));
    assert_eq!(CodecParams::default(), CodecParams::None);
}

#[test]
fn the_messages_name_the_field() {
    let message = CodecParams::g726(9, G726Packing::Aal2).unwrap_err().to_string();
    assert!(message.contains("bits") && message.contains('9'), "{message}");
    let message = CodecParams::av1(Bytes::new()).unwrap_err().to_string();
    assert!(message.contains("sequence_header"), "{message}");
}
