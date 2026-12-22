use std::collections::HashSet;

use super::*;

#[test]
fn every_codec_is_listed_once_and_its_name_round_trips() {
    let unique: HashSet<Codec> = Codec::ALL.into_iter().collect();
    assert_eq!(unique.len(), Codec::ALL.len(), "listed once");
    let names: HashSet<&str> = Codec::ALL.into_iter().map(Codec::as_str).collect();
    assert_eq!(names.len(), Codec::ALL.len(), "one name each");
    for codec in Codec::ALL {
        assert_eq!(Codec::parse(codec.as_str()), Some(codec), "{codec:?}");
        assert_eq!(Codec::parse(&codec.as_str().to_ascii_uppercase()), Some(codec), "case-insensitive");
        assert!(codec.as_str().len() <= 16, "{codec:?}: the parse bound would refuse its own name");
    }
}

#[test]
fn the_declaration_order_is_the_listing_order() {
    let mut sorted = Codec::ALL;
    sorted.sort();
    assert_eq!(sorted, Codec::ALL, "Codec::ALL follows the declaration, and Ord follows it too");
}

#[test]
fn kinds() {
    use Codec::*;
    for codec in [H264, H265, Jpeg, Vp8, Vp9, Av1, Mpeg4Video, Mpeg12Video, PassVideo] {
        assert_eq!(codec.kind(), MediaKind::Video, "{codec:?}");
    }
    for codec in [Opus, Pcma, Pcmu, Aac, L16, G722, G726, MpegAudio, Ac3, Eac3, Flac, L8, L24, PassAudio] {
        assert_eq!(codec.kind(), MediaKind::Audio, "{codec:?}");
    }
    for codec in [Klv, PassData] {
        assert_eq!(codec.kind(), MediaKind::Data, "{codec:?}");
    }
    assert_eq!(MediaKind::ALL, [MediaKind::Video, MediaKind::Audio], "no egress meets a data track by accident");
    assert_eq!(MediaKind::WITH_DATA, [MediaKind::Video, MediaKind::Audio, MediaKind::Data]);
    assert_eq!(MediaKind::Data.as_str(), "data");
    let passing: Vec<Codec> = Codec::ALL.into_iter().filter(|c| c.is_pass_through()).collect();
    assert_eq!(passing, [PassVideo, PassAudio, PassData]);
}

#[test]
fn the_aliases_a_query_or_a_fragment_will_use() {
    use Codec::*;
    let aliases = [
        ("avc", H264),
        ("hevc", H265),
        ("mjpeg", Jpeg),
        ("alaw", Pcma),
        ("mulaw", Pcmu),
        ("pcm", L16),
        ("mp4v", Mpeg4Video),
        ("mp4v-es", Mpeg4Video),
        ("mpeg4", Mpeg4Video),
        ("mpeg2", Mpeg12Video),
        ("mpeg1", Mpeg12Video),
        ("mpv", Mpeg12Video),
        ("mp3", MpegAudio),
        ("mp2", MpegAudio),
        ("ac-3", Ac3),
        ("ec3", Eac3),
        ("e-ac-3", Eac3),
        ("pcm24", L24),
        ("smpte336m", Klv),
        ("MP3", MpegAudio),
    ];
    for (alias, codec) in aliases {
        assert_eq!(Codec::parse(alias), Some(codec), "{alias}");
    }
    assert_eq!(Codec::parse("mpeg4-generic"), Some(Aac), "MPEG-4 audio, not MPEG-4 video");
    assert_eq!(Codec::parse("nonsense"), None);
    assert_eq!(Codec::parse(""), None);
}

#[test]
fn a_name_longer_than_sixteen_bytes_is_refused_unread() {
    assert_eq!(Codec::parse("h264"), Some(Codec::H264));
    assert_eq!(Codec::parse(&"h264".repeat(5)), None);
    assert_eq!(Codec::parse("pass-video-padded!"), None, "17 bytes");
    assert_eq!(Codec::parse("pass-video"), Some(Codec::PassVideo));
}

#[test]
fn only_the_two_nal_codecs_are_nal_based() {
    let nal: Vec<Codec> = Codec::ALL.into_iter().filter(|c| c.is_nal_based()).collect();
    assert_eq!(nal, [Codec::H264, Codec::H265]);
}

/// The clock contract of the module doc, one line per codec.
#[test]
fn the_clock_contract() {
    use ClockRule::*;
    let expected = [
        (Codec::H264, Fixed(90_000)),
        (Codec::H265, Fixed(90_000)),
        (Codec::Jpeg, Fixed(90_000)),
        (Codec::Vp8, Fixed(90_000)),
        (Codec::Vp9, Fixed(90_000)),
        (Codec::Av1, Fixed(90_000)),
        (Codec::Mpeg4Video, Fixed(90_000)),
        (Codec::Mpeg12Video, Fixed(90_000)),
        (Codec::Klv, Fixed(90_000)),
        (Codec::Opus, Fixed(48_000)),
        (Codec::G722, Fixed(8_000)),
        (Codec::G726, Fixed(8_000)),
        (Codec::MpegAudio, Fixed(90_000)),
        (Codec::Aac, SampleRate),
        (Codec::Pcma, SampleRate),
        (Codec::Pcmu, SampleRate),
        (Codec::L8, SampleRate),
        (Codec::L16, SampleRate),
        (Codec::L24, SampleRate),
        (Codec::Ac3, SampleRate),
        (Codec::Eac3, SampleRate),
        (Codec::Flac, SampleRate),
        (Codec::PassVideo, Declared),
        (Codec::PassAudio, Declared),
        (Codec::PassData, Declared),
    ];
    assert_eq!(expected.len(), Codec::ALL.len(), "a row for every codec");
    for (codec, rule) in expected {
        assert_eq!(codec.clock_rule(), rule, "{codec:?}");
    }
    for codec in Codec::ALL.into_iter().filter(|c| c.kind() == MediaKind::Video) {
        assert!(matches!(codec.clock_rule(), Fixed(90_000) | Declared), "{codec:?}: every picture runs at 90 kHz");
    }
}

#[test]
fn g722_counts_16k_samples_on_an_8k_clock() {
    let track = TrackInfo::audio(Codec::G722, 8_000, 1);
    assert_eq!(track.sample_rate(), Some(16_000));
    assert_eq!(track.validate(), Ok(()));
    assert!(TrackInfo::audio(Codec::G722, 16_000, 1).validate().is_err(), "the clock is 8000, not the sample rate");
}

#[test]
fn mpeg_audio_runs_on_a_90k_clock_and_keeps_its_sample_rate_in_the_params() {
    let bare = TrackInfo::audio(Codec::MpegAudio, 90_000, 2);
    assert_eq!(bare.sample_rate(), None, "nothing announced");
    let params = CodecParams::mpeg_audio(3, false, 44_100).unwrap();
    let track = bare.clone().with_params(params);
    assert_eq!(track.sample_rate(), Some(44_100));
    assert_eq!(track.validate(), Ok(()));
    assert!(TrackInfo::audio(Codec::MpegAudio, 44_100, 2).validate().is_err(), "RTP's clock, not the sample rate");
}

#[test]
fn the_sample_rate_is_the_clock_for_the_rest() {
    for (codec, rate) in [
        (Codec::Opus, 48_000),
        (Codec::Aac, 44_100),
        (Codec::Pcma, 8_000),
        (Codec::Pcma, 16_000),
        (Codec::L16, 44_100),
        (Codec::L24, 96_000),
        (Codec::L8, 8_000),
        (Codec::Ac3, 48_000),
        (Codec::Eac3, 48_000),
        (Codec::Flac, 44_100),
        (Codec::G726, 8_000),
    ] {
        let track = TrackInfo::audio(codec, rate, 2);
        assert_eq!(track.sample_rate(), Some(rate), "{codec:?}");
    }
    assert_eq!(TrackInfo::video(Codec::H264).sample_rate(), None);
    assert_eq!(TrackInfo::data(Codec::Klv).sample_rate(), None);
}

#[test]
fn a_track_that_disagrees_with_itself_is_refused() {
    for codec in Codec::ALL {
        let ok = match codec.kind() {
            MediaKind::Video => TrackInfo::video(codec),
            MediaKind::Data => TrackInfo::data(codec),
            MediaKind::Audio => {
                let rate = match codec.clock_rule() {
                    ClockRule::Fixed(rate) => rate,
                    ClockRule::SampleRate | ClockRule::Declared => 48_000,
                };
                TrackInfo::audio(codec, rate, 2)
            }
        };
        assert_eq!(ok.validate(), Ok(()), "{codec:?}");
        let mut wrong_kind = ok.clone();
        wrong_kind.kind = if ok.kind == MediaKind::Video { MediaKind::Audio } else { MediaKind::Video };
        assert!(wrong_kind.validate().is_err(), "{codec:?} under another kind");
        let mut no_clock = ok.clone();
        no_clock.clock_rate = 0;
        assert!(no_clock.validate().is_err(), "{codec:?} with no clock");
    }
    let mut mute = TrackInfo::audio(Codec::Opus, 48_000, 2);
    mute.channels = 0;
    assert!(mute.validate().is_err(), "a sound with no channel");
    let vp9 = CodecParams::vp9(0, 8, Subsampling::Yuv420, 640, 480).unwrap();
    assert!(TrackInfo::video(Codec::Vp8).with_params(vp9.clone()).validate().is_err(), "VP9 params on a VP8 track");
    assert_eq!(TrackInfo::video(Codec::Vp9).with_params(vp9).validate(), Ok(()));
    assert_eq!(TrackInfo::video(Codec::H264).validate(), Ok(()), "no params is a track that has not been described");
}

#[test]
fn the_data_track_is_on_the_pictures_clock() {
    let klv = TrackInfo::data(Codec::Klv);
    assert_eq!((klv.kind, klv.clock_rate, klv.channels), (MediaKind::Data, 90_000, 1));
}
