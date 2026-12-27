use super::*;

/// `config=400023203fc0` of FFmpeg's RTP muxer: AAC-LC, 48 kHz, stereo.
const CONFIG: [u8; 6] = [0x40, 0x00, 0x23, 0x20, 0x3F, 0xC0];

#[test]
fn reads_the_config_ffmpeg_sends() {
    let config = parse_stream_mux_config(&CONFIG).expect("config");
    assert_eq!(config.audio_mux_version, 0);
    assert_eq!(config.num_sub_frames, 0);
    assert_eq!(config.asc.as_ref(), &[0x11, 0x90]);
    assert_eq!((config.audio.object_type, config.audio.core_rate, config.audio.channel_configuration), (2, 48_000, 2));
    assert!(!config.other_data);
}

#[test]
fn takes_payloads_with_the_config_out_of_band() {
    let config = parse_stream_mux_config(&CONFIG).expect("config");
    let mut element = vec![3u8];
    element.extend([0xAA, 0xBB, 0xCC]);
    let parsed = parse_audio_mux_element(&element, Some(&config), false).expect("element");
    assert_eq!(parsed.frames, vec![Bytes::from_static(&[0xAA, 0xBB, 0xCC])]);
    assert!(parsed.config.is_none());
    // A payload of 300 bytes: 255 then 45.
    let mut long = vec![255u8, 45];
    long.extend(vec![7u8; 300]);
    let parsed = parse_audio_mux_element(&long, Some(&config), false).expect("long");
    assert_eq!(parsed.frames.first().map(Bytes::len), Some(300));
    assert_eq!(parse_audio_mux_element(&element, None, false), Err(LatmError::NoConfig));
    assert_eq!(parse_audio_mux_element(&[5, 1, 2], Some(&config), false), Err(LatmError::Truncated));
}

#[test]
fn takes_an_in_band_config_at_any_bit_offset() {
    // useSameStreamMux 0, the 44 bits of the config, a length of 3 and three bytes: not byte aligned.
    let mut bits: Vec<bool> = vec![false];
    bits.extend(CONFIG.iter().flat_map(|byte| (0..8).rev().map(move |i| (byte >> i) & 1 == 1)).take(44));
    for byte in [3u8, 0xAA, 0xBB, 0xCC] {
        bits.extend((0..8).rev().map(|i| (byte >> i) & 1 == 1));
    }
    let element: Vec<u8> =
        bits.chunks(8).map(|c| c.iter().enumerate().fold(0u8, |a, (i, b)| a | (u8::from(*b) << (7 - i)))).collect();
    let parsed = parse_audio_mux_element(&element, None, true).expect("element");
    assert_eq!(parsed.frames, vec![Bytes::from_static(&[0xAA, 0xBB, 0xCC])]);
    assert_eq!(parsed.config.map(|c| c.asc), Some(Bytes::from_static(&[0x11, 0x90])));
    // useSameStreamMux 1 reuses the one given.
    let config = parse_stream_mux_config(&CONFIG).expect("config");
    let reuse = parse_audio_mux_element(&[0x80 | 1, 0xAA, 0xBB, 0xCC, 0x80], Some(&config), true).expect("reuse");
    assert_eq!(reuse.frames.len(), 1);
}

#[test]
fn refuses_shapes_it_does_not_carry() {
    // audioMuxVersion 1 with audioMuxVersionA 1.
    assert_eq!(parse_stream_mux_config(&[0xC0, 0, 0, 0]), Err(LatmError::Unsupported("audioMuxVersionA")));
    // allStreamsSameTimeFraming 0.
    assert_eq!(
        parse_stream_mux_config(&[0x00, 0, 0, 0, 0, 0]),
        Err(LatmError::Unsupported("streams without the same time framing"))
    );
    for cut in 0..CONFIG.len() {
        assert!(parse_stream_mux_config(CONFIG.get(..cut).unwrap_or(&[])).is_err());
    }
}
