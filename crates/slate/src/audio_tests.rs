use super::*;
use oxrtc_audio::g711;

fn track(codec: Codec, rate: u32, channels: u16) -> TrackInfo {
    TrackInfo::audio(codec, rate, channels)
}

fn aac_track(rate_index: u8, channels: u8) -> TrackInfo {
    let config = aac_lc_config(rate_index, channels).unwrap();
    let rate = oxrtc_core::aac::RATES[usize::from(rate_index)];
    let mut t = TrackInfo::audio(Codec::Aac, rate, u16::from(channels));
    t.params = CodecParams::Aac { config };
    t
}

/// The tracks every supported codec is made for.
fn every_supported() -> Vec<TrackInfo> {
    let mut all = vec![
        track(Codec::Pcma, 8000, 1),
        track(Codec::Pcmu, 8000, 1),
        track(Codec::L16, 44_100, 2),
        track(Codec::L24, 48_000, 2),
        track(Codec::L8, 8000, 1),
        track(Codec::G722, 8000, 1),
        track(Codec::Opus, 48_000, 2),
    ];
    all.push(aac_track(4, 2));
    let mut mpa = track(Codec::MpegAudio, 90_000, 2);
    mpa.params = CodecParams::MpegAudio { layer: 3, mpeg2: false, sample_rate: 44_100 };
    all.push(mpa);
    all
}

#[test]
fn g711_silence_is_the_lowest_level_of_its_law() {
    assert_eq!(g711::decode_ulaw(0xFF), 0);
    let smallest = (0..=255u8).map(|c| g711::decode_alaw(c).unsigned_abs()).min().unwrap();
    assert_eq!(g711::decode_alaw(0xD5).unsigned_abs(), smallest);
    assert_eq!(smallest, 8);
    let ulaw = Silence::new(&track(Codec::Pcmu, 8000, 1)).unwrap();
    assert_eq!(ulaw.frame().as_ref(), &[0xFF; 160][..]);
    let alaw = Silence::new(&track(Codec::Pcma, 8000, 2)).unwrap();
    assert_eq!(alaw.frame().as_ref(), &[0xD5; 320][..]);
}

#[test]
fn pcm_silence_has_the_size_of_twenty_milliseconds() {
    assert_eq!(Silence::new(&track(Codec::L16, 48_000, 2)).unwrap().frame().len(), 960 * 2 * 2);
    assert_eq!(Silence::new(&track(Codec::L24, 16_000, 1)).unwrap().frame().len(), 320 * 3);
    let eight = Silence::new(&track(Codec::L8, 8000, 1)).unwrap();
    assert_eq!(eight.frame().as_ref(), &[0x80; 160][..]);
    assert!(Silence::new(&track(Codec::L16, 44_100, 1)).unwrap().frame_duration() > Duration::from_millis(19));
}

#[test]
fn every_audio_codec_is_made_or_refused_by_name() {
    for codec in Codec::ALL.into_iter().filter(|c| c.kind() == MediaKind::Audio) {
        let made = every_supported().iter().find(|t| t.codec == codec).map(Silence::new);
        match (supports(codec), made) {
            (true, Some(Ok(_))) => {}
            (false, None) => {
                let rate = if codec == Codec::PassAudio { 8000 } else { 48_000 };
                let refused = Silence::new(&track(codec, rate, 2)).unwrap_err();
                assert_eq!(refused, SilenceError::Unsupported(codec.as_str()), "{codec:?}");
            }
            other => panic!("{codec:?}: {other:?}"),
        }
    }
    assert!(matches!(Silence::new(&TrackInfo::video(Codec::H264)), Err(SilenceError::NotAudio)));
}

#[test]
fn rates_channels_and_clocks_outside_the_codec_are_refused() {
    let refused = |t: TrackInfo| Silence::new(&t).unwrap_err();
    assert!(matches!(refused(track(Codec::Pcma, 7999, 1)), SilenceError::Clock { .. }));
    assert!(matches!(refused(track(Codec::L16, 192_001, 1)), SilenceError::Clock { .. }));
    assert!(matches!(refused(track(Codec::L16, 8000, 0)), SilenceError::Channels { .. }));
    assert!(matches!(refused(track(Codec::L16, 8000, 9)), SilenceError::Channels { .. }));
    assert!(matches!(refused(track(Codec::G722, 16_000, 1)), SilenceError::Clock { .. }));
    assert!(matches!(refused(track(Codec::G722, 8000, 2)), SilenceError::Channels { .. }));
    assert!(matches!(refused(track(Codec::Opus, 16_000, 1)), SilenceError::Clock { .. }));
    assert!(matches!(refused(track(Codec::Opus, 48_000, 3)), SilenceError::Channels { .. }));
    assert!(matches!(refused(track(Codec::Aac, 48_000, 2)), SilenceError::Aac(_)));
}

#[test]
fn opus_silence_is_the_celt_silence_packet() {
    assert_eq!(Silence::new(&track(Codec::Opus, 48_000, 1)).unwrap().frame().as_ref(), &[0xF8, 0xFF, 0xFE]);
    assert_eq!(Silence::new(&track(Codec::Opus, 48_000, 2)).unwrap().frame().as_ref(), &[0xFC, 0xFF, 0xFE]);
}

#[test]
fn g722_silence_decodes_to_almost_nothing_from_rest_and_mid_stream() {
    let silence = Silence::new(&track(Codec::G722, 8000, 1)).unwrap();
    assert_eq!(silence.frame().as_ref(), &[0xFF; 160][..]);
    let mut decoder = oxrtc_audio::g722::Decoder::new();
    let mut pcm = Vec::new();
    for round in 0..300 {
        pcm.clear();
        decoder.decode(silence.frame(), &mut pcm);
        let loudest = pcm.iter().map(|x| x.unsigned_abs()).max().unwrap();
        assert!(loudest <= if round == 0 { 3 } else { 2 }, "round {round}: {loudest}");
    }
}

#[test]
fn aac_blocks_exist_for_every_channel_configuration_and_nothing_else() {
    let lengths: Vec<usize> = (1..=7).map(|c| aac_silence_block(c).unwrap().len()).collect();
    assert_eq!(lengths, [4, 6, 10, 13, 15, 19, 24]);
    assert_eq!(aac_silence_block(1).unwrap(), [0, 0, 0, 7]);
    assert!(aac_silence_block(0).is_none());
    assert!(aac_silence_block(8).is_none());
}

#[test]
fn the_aac_config_written_here_is_the_one_the_core_reads() {
    for index in 0..=12u8 {
        for channels in 1..=7u8 {
            let config = aac_lc_config(index, channels).unwrap();
            let parsed = AudioConfig::parse(&config).unwrap();
            assert_eq!(
                (parsed.object_type, parsed.core_rate_index, parsed.channel_configuration, parsed.frame_length),
                (2, Some(index), channels, 1024)
            );
            let silence = Silence::new(&aac_track(index, channels)).unwrap();
            assert_eq!(silence.frame().as_ref(), aac_silence_block(channels).unwrap().as_slice());
        }
    }
    assert!(aac_lc_config(13, 2).is_none() && aac_lc_config(3, 0).is_none() && aac_lc_config(3, 8).is_none());
}

#[test]
fn an_aac_config_that_is_not_lc_or_has_no_fixed_layout_is_refused() {
    let mut main = aac_track(4, 2);
    main.params = CodecParams::Aac { config: Bytes::from_static(&[0x0A, 0x10]) };
    assert!(matches!(Silence::new(&main), Err(SilenceError::Aac(_))), "{:?}", Silence::new(&main).err());
    let mut pce = aac_track(4, 2);
    pce.params = CodecParams::Aac { config: Bytes::from_static(&[0x12, 0x00]) };
    assert!(matches!(Silence::new(&pce), Err(SilenceError::Aac(_))));
    pce.params = CodecParams::Aac { config: Bytes::from_static(&[0xFF]) };
    assert!(matches!(Silence::new(&pce), Err(SilenceError::Aac(_))));
}

#[test]
fn frames_come_at_the_codecs_cadence_and_their_durations_add_up() {
    for track in every_supported() {
        let mut silence = Silence::new(&track).unwrap();
        let mut out = Vec::new();
        let mut now = Duration::ZERO;
        while now <= Duration::from_secs(10) {
            silence.poll(now, &mut out);
            now += Duration::from_millis(7);
        }
        let total = silence.frame_duration() * u32::try_from(out.len()).unwrap();
        let drift = total.abs_diff(Duration::from_secs(10)).as_secs_f64();
        assert!(drift < 0.06, "{:?}: {} frames last {total:?}", track.codec, out.len());
        assert!(out.windows(2).all(|w| w[1].pts - w[0].pts == out[1].pts - out[0].pts), "{:?}", track.codec);
        assert_eq!(out[0].pts, 0);
        let step = out[1].pts - out[0].pts;
        let per_second = i64::from(track.clock_rate) * 1000 / step;
        assert!(
            (per_second - 1000 * 1000 / i64::try_from(silence.frame_duration().as_millis()).unwrap()).abs() < 80_000,
            "{:?}",
            track.codec
        );
    }
}

#[test]
fn the_first_poll_gives_the_first_frame_at_once_and_next_due_follows() {
    let mut silence = Silence::new(&track(Codec::Pcma, 8000, 1)).unwrap();
    assert_eq!(silence.next_due(), Duration::ZERO);
    let mut out = Vec::new();
    silence.poll(Duration::ZERO, &mut out);
    assert_eq!(out.len(), 1);
    assert_eq!(silence.next_due(), Duration::from_millis(20));
    silence.poll(Duration::from_millis(19), &mut out);
    assert_eq!(out.len(), 1);
    silence.poll(Duration::from_millis(20), &mut out);
    assert_eq!(out.len(), 2);
    assert_eq!(out[1].pts, 160);
}

#[test]
fn a_long_pause_skips_ahead_instead_of_bursting() {
    let mut silence = Silence::new(&track(Codec::Opus, 48_000, 1)).unwrap();
    let mut out = Vec::new();
    silence.poll(Duration::from_secs(600), &mut out);
    assert_eq!(out.len(), usize::try_from(MAX_CATCH_UP).unwrap());
    assert_eq!(out.last().unwrap().pts, 600 * 50 * 960);
    assert!(out.windows(2).all(|w| w[1].pts - w[0].pts == 960));
    silence.poll(Duration::from_secs(u64::MAX / 4_000_000_000), &mut out);
}
