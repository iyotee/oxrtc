use std::sync::Arc;
use std::time::{Duration, SystemTime};

use oxrtc_core::{Drivers, GapConfig, GapFile, Limits};

use super::*;

fn request(shape: Vec<TrackInfo>, config: GapConfig) -> GapRequest {
    GapRequest {
        stream: "garden".into(),
        cause: GapCause::Away,
        shape,
        since: SystemTime::now(),
        config: Arc::new(config),
    }
}

fn opus() -> TrackInfo {
    TrackInfo::audio(Codec::Opus, 48_000, 2)
}

#[test]
fn the_maker_makes_h264_and_every_sound_the_slate_crate_makes_and_nothing_else() {
    let maker = ComposedMaker;
    for codec in [Codec::H264, Codec::Opus, Codec::Aac, Codec::Pcma, Codec::Pcmu, Codec::G722, Codec::MpegAudio] {
        assert!(maker.supports(codec), "{codec:?}");
    }
    for codec in [Codec::H265, Codec::Jpeg, Codec::Vp8, Codec::Vp9, Codec::Av1] {
        assert!(!maker.supports(codec), "{codec:?}");
    }
}

#[test]
fn a_picture_and_a_sound_are_one_run_with_the_picture_first() {
    let shape = vec![TrackInfo::video(Codec::H264), opus()];
    let mut run = ComposedMaker.open(&request(shape, GapConfig::default())).expect("a run");
    let tracks = run.tracks();
    assert_eq!(tracks.iter().map(|t| t.codec).collect::<Vec<_>>(), [Codec::H264, Codec::Opus]);
    let mut frames = Vec::new();
    run.poll(Duration::ZERO, &mut frames);
    let first = frames.first().expect("a first frame");
    assert_eq!((first.track, first.keyframe), (0, true), "the picture's keyframe leads");
    assert!(frames.iter().any(|f| f.track == 1), "the sound is there too");
    // The tracks' own clocks: nothing moves backwards within a track.
    run.poll(Duration::from_millis(500), &mut frames);
    for track in 0..2 {
        let pts: Vec<i64> = frames.iter().filter(|f| f.track == track).map(|f| f.pts).collect();
        assert!(pts.windows(2).all(|w| w[0] <= w[1]), "track {track}: {pts:?}");
    }
    assert!(run.next_due() > Duration::ZERO || frames.len() > 1);
}

#[test]
fn a_sound_alone_is_a_run_and_a_codec_it_cannot_make_is_refused() {
    let alone = ComposedMaker.open(&request(vec![opus()], GapConfig::default()));
    assert_eq!(alone.map(|run| run.tracks().len()).ok(), Some(1));
    let refused = ComposedMaker.open(&request(vec![TrackInfo::video(Codec::H265)], GapConfig::default()));
    assert_eq!(refused.err(), Some(GapError::Unsupported(Codec::H265)));
    let empty = ComposedMaker.open(&request(Vec::new(), GapConfig::default()));
    assert!(empty.is_err());
}

#[test]
fn a_file_or_an_image_is_refused_rather_than_shown_as_something_else() {
    let file = GapConfig {
        file: Some(GapFile { name: "away.mp4".into(), bytes: bytes::Bytes::from_static(b"x") }),
        ..GapConfig::default()
    };
    let image = GapConfig { image: Some(bytes::Bytes::from_static(b"x")), ..GapConfig::default() };
    for config in [file, image] {
        let error = ComposedMaker.open(&request(vec![TrackInfo::video(Codec::H264)], config)).err();
        assert!(matches!(error, Some(GapError::Failed(_))), "{error:?}");
    }
}

fn loaded(yaml: &str) -> Arc<LoadedAlways> {
    let (config, _) = oxrtc_api::config::parse(yaml).expect("the section parses");
    Arc::new(config.always_available.load().expect("it loads"))
}

#[tokio::test]
async fn install_gives_the_hub_the_sections_answer_and_a_removed_section_takes_it_back() {
    let hub = Hub::new(Drivers::new(), Limits::default());
    let on = loaded("always_available:\n  streams:\n    garden: {}\n    '~^cam': {text: {offline: back soon}}\n");
    assert!(install(&hub, &on));
    assert!(hub.gap_maker().is_some());
    assert!(hub.gap_config("garden").is_some());
    let cam = hub.gap_config("cam7").expect("a pattern covers a name nobody listed");
    assert_eq!(cam.text.away.as_deref(), Some("back soon"));
    assert!(hub.gap_config("plain").is_none(), "an unlisted stream has none");

    assert!(!install(&hub, &loaded("always_available:\n")), "the section is off");
    assert!(hub.gap_config("garden").is_none(), "its answers went with it");

    // With no section at all, the operator's maintenance slate still has its maker.
    let plain = Hub::new(Drivers::new(), Limits::default());
    assert!(!install(&plain, &loaded("")));
    assert!(plain.gap_maker().is_some(), "POST /api/slate would answer 501");
    assert!(plain.gap_config("garden").is_none(), "and no stream has a slate of its own");
}
