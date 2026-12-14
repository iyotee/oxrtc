use std::sync::Arc;
use std::time::{Duration, SystemTime};

use super::*;

fn request(shape: Shape) -> GapRequest {
    GapRequest {
        stream: "garden".into(),
        cause: GapCause::Away,
        shape,
        since: SystemTime::UNIX_EPOCH,
        config: Arc::new(GapConfig::default()),
    }
}

#[test]
fn the_default_config_is_inside_every_bound() {
    assert_eq!(GapConfig::default().check(), Ok(()));
}

#[test]
fn every_bound_is_refused_with_its_reason() {
    let long = Some("x".repeat(MAX_TEXT_BYTES + 1));
    let cases: Vec<(GapConfig, &str)> = vec![
        (GapConfig { text: GapText { forced: long, ..GapText::default() }, ..GapConfig::default() }, "text"),
        (GapConfig { width: 8, ..GapConfig::default() }, "picture"),
        (GapConfig { height: MAX_HEIGHT + 1, ..GapConfig::default() }, "picture"),
        (GapConfig { fps: Some(31), ..GapConfig::default() }, "fps"),
        (GapConfig { fps: Some(0), ..GapConfig::default() }, "fps"),
        (GapConfig { max_active: 0, ..GapConfig::default() }, "max_active"),
        (GapConfig { max_active: MAX_ACTIVE_CEILING + 1, ..GapConfig::default() }, "max_active"),
        (GapConfig { image: Some(Bytes::from(vec![0u8; MAX_IMAGE_BYTES + 1])), ..GapConfig::default() }, "image"),
        (
            GapConfig {
                file: Some(GapFile { name: "a.mp4".into(), bytes: Bytes::new() }),
                tracks: Some(vec![TrackInfo::video(Codec::H264)]),
                ..GapConfig::default()
            },
            "exclusive",
        ),
    ];
    for (config, word) in cases {
        match config.check() {
            Err(GapError::Invalid(reason)) => assert!(reason.contains(word), "{reason} lacks {word}"),
            other => panic!("expected a refusal naming {word}, got {other:?}"),
        }
    }
}

#[test]
fn a_cause_round_trips_through_its_name() {
    for cause in GapCause::ALL {
        assert_eq!(GapCause::parse(cause.name()), Some(cause));
    }
    assert_eq!(GapCause::parse("offline"), None);
}

#[test]
fn text_is_looked_up_by_cause() {
    let text = GapText { refused: Some("NO".into()), ..GapText::default() };
    assert_eq!(text.of(GapCause::Refused), Some("NO"));
    for cause in GapCause::ALL.into_iter().filter(|cause| *cause != GapCause::Refused) {
        assert_eq!(text.of(cause), None);
    }
}

#[test]
fn the_no_op_maker_makes_nothing_and_names_the_codec() {
    let maker = NoGapMaker;
    assert!(Codec::ALL.into_iter().all(|codec| !maker.supports(codec)));
    let opened = maker.open(&request(vec![TrackInfo::video(Codec::H265)]));
    assert!(matches!(opened, Err(GapError::Unsupported(Codec::H265))));
    let opened = maker.open(&request(Vec::new()));
    assert!(matches!(opened, Err(GapError::Unsupported(Codec::H264))));
}

#[test]
fn a_cutover_never_waits_longer_than_the_slate_may_hold() {
    assert!(CUTOVER_MAX_AGE < CUTOVER_NO_KEYFRAME);
    assert!(CUTOVER_MAX_BYTES <= MAX_CACHED_BYTES);
    assert!(Duration::from_millis(500) < CUTOVER_MAX_AGE);
}
