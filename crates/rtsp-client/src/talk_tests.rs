use super::*;

#[test]
fn the_codecs_a_speaker_names_are_the_ones_the_sound_adapter_takes() {
    assert_eq!(codec_of("pcma", 8, ""), Some((Codec::Pcma, CodecParams::None)));
    assert_eq!(codec_of("pcmu", 0, ""), Some((Codec::Pcmu, CodecParams::None)));
    assert_eq!(codec_of("opus", 111, ""), Some((Codec::Opus, CodecParams::None)));
    assert_eq!(codec_of("g722", 9, ""), Some((Codec::G722, CodecParams::None)));
    assert_eq!(codec_of("l16", 96, ""), Some((Codec::L16, CodecParams::None)));
    // No rtpmap at all: the static payload types of RFC 3551.
    assert_eq!(codec_of("", 8, ""), Some((Codec::Pcma, CodecParams::None)));
    assert_eq!(codec_of("", 0, ""), Some((Codec::Pcmu, CodecParams::None)));
    assert_eq!(codec_of("", 9, ""), Some((Codec::G722, CodecParams::None)));
    assert_eq!(codec_of("", 96, ""), None);
    // Pictures and what the core does not carry are no speaker.
    assert_eq!(codec_of("h264", 96, ""), None);
    assert_eq!(codec_of("vnd.onvif.metadata", 107, ""), None);
    assert_eq!(codec_of("speex", 97, ""), None);
}

#[test]
fn g726_names_carry_their_bit_rate_and_packing() {
    let (codec, params) = codec_of("g726-32", 97, "").unwrap();
    assert_eq!((codec, params), (Codec::G726, CodecParams::g726(4, G726Packing::Rfc3551).unwrap()));
    let (_, params) = codec_of("aal2-g726-24", 97, "").unwrap();
    assert_eq!(params, CodecParams::g726(3, G726Packing::Aal2).unwrap());
    assert_eq!(codec_of("g726-33", 97, ""), None);
    assert_eq!(codec_of("g726-", 97, ""), None);
}

#[test]
fn aac_needs_its_config_and_it_is_read_as_hex() {
    let fmtp =
        "streamtype=5;profile-level-id=1;mode=AAC-hbr;sizelength=13;indexlength=3;indexdeltalength=3;config=1408";
    let (codec, params) = codec_of("mpeg4-generic", 98, fmtp).unwrap();
    assert_eq!(codec, Codec::Aac);
    assert_eq!(params, CodecParams::Aac { config: vec![0x14, 0x08].into() });
    assert_eq!(codec_of("mpeg4-generic", 98, "mode=AAC-hbr"), None, "no config, no speaker line");
    assert_eq!(codec_of("mpeg4-generic", 98, "config=14zz"), None);
    assert_eq!(codec_of("mpeg4-generic", 98, "config=140"), None, "an odd number of digits");
    assert_eq!(codec_of("mpeg4-generic", 98, &format!("config={}", "ab".repeat(MAX_FMTP_BYTES))), None);
}

#[test]
fn hex_reads_pairs_and_refuses_the_rest() {
    assert_eq!(hex("00ff10"), Some(vec![0, 255, 16]));
    assert_eq!(hex("00FF"), Some(vec![0, 255]));
    for bad in ["", "0", "0g", "+1", "0x"] {
        assert_eq!(hex(bad), None, "{bad:?}");
    }
}
