// Test code: a failed expectation is a panic by design.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use oxrtc_onvif::config::{Bounds, VideoSourceConfig};
use oxrtc_onvif::encoder::VideoEncoderConfig;

use super::*;

fn profile(token: &str, encoding: VideoEncoding, width: u32, height: u32, kbit: u32) -> Profile {
    Profile {
        token: token.into(),
        name: token.into(),
        video_encoder: Some(VideoEncoderConfig {
            token: format!("enc-{token}"),
            encoding,
            width,
            height,
            bitrate: Some(kbit),
            ..VideoEncoderConfig::default()
        }),
        ..Profile::default()
    }
}

/// The camera of the plan: 4K H.265, 1080p H.264, 360p MJPEG, and a profile
/// that only carries metadata, listed first.
fn camera() -> Vec<Profile> {
    vec![
        Profile { token: "meta".into(), ..Profile::default() },
        profile("p4k", VideoEncoding::H265, 3840, 2160, 8000),
        profile("p1080", VideoEncoding::H264, 1920, 1080, 4000),
        profile("p360", VideoEncoding::Jpeg, 640, 360, 500),
    ]
}

fn tokens(list: Vec<&Profile>) -> Vec<String> {
    list.into_iter().map(|p| p.token.clone()).collect()
}

fn pick(selector: &Selector) -> Vec<String> {
    tokens(candidates(&camera(), selector, Need::Stream).unwrap())
}

#[test]
fn main_is_the_biggest_picture_a_browser_plays_and_h265_is_the_last_resort() {
    assert_eq!(pick(&Selector::Kind(ProfileKind::Main)), ["p1080", "p360", "p4k"]);
}

#[test]
fn best_takes_h265_when_it_is_the_biggest() {
    assert_eq!(pick(&Selector::Kind(ProfileKind::Best)), ["p4k", "p1080", "p360"]);
}

#[test]
fn sub_is_the_smallest_video_and_lowest_the_smallest_of_all() {
    assert_eq!(pick(&Selector::Kind(ProfileKind::Sub)), ["p360", "p1080", "p4k"]);
    assert_eq!(pick(&Selector::Kind(ProfileKind::Lowest)), ["p360", "p1080", "p4k"]);
    let mut cam = camera();
    cam.push(profile("tiny265", VideoEncoding::H265, 320, 180, 100));
    let sub = tokens(candidates(&cam, &Selector::Kind(ProfileKind::Sub), Need::Stream).unwrap());
    let lowest = tokens(candidates(&cam, &Selector::Kind(ProfileKind::Lowest), Need::Stream).unwrap());
    assert_eq!(sub[0], "p360", "sub prefers what a browser plays");
    assert_eq!(lowest[0], "tiny265", "lowest is the smallest whatever the codec");
}

#[test]
fn a_ties_is_broken_by_bitrate_then_by_the_cameras_order() {
    let cam = vec![
        profile("a", VideoEncoding::H264, 1280, 720, 1000),
        profile("b", VideoEncoding::H264, 1280, 720, 2000),
        profile("c", VideoEncoding::H264, 1280, 720, 2000),
    ];
    let main = tokens(candidates(&cam, &Selector::Kind(ProfileKind::Main), Need::Stream).unwrap());
    assert_eq!(main, ["b", "c", "a"]);
    let sub = tokens(candidates(&cam, &Selector::Kind(ProfileKind::Sub), Need::Stream).unwrap());
    assert_eq!(sub, ["a", "b", "c"]);
}

#[test]
fn a_size_the_camera_did_not_give_is_never_the_smallest() {
    let cam =
        vec![profile("blank", VideoEncoding::H264, 0, 0, 0), profile("small", VideoEncoding::H264, 640, 480, 500)];
    let sub = tokens(candidates(&cam, &Selector::Kind(ProfileKind::Sub), Need::Stream).unwrap());
    assert_eq!(sub, ["small", "blank"]);
    let main = tokens(candidates(&cam, &Selector::Kind(ProfileKind::Main), Need::Stream).unwrap());
    assert_eq!(main, ["small", "blank"]);
}

#[test]
fn a_codec_choice_keeps_only_that_codec() {
    assert_eq!(pick(&Selector::Kind(ProfileKind::H264)), ["p1080"]);
    assert_eq!(pick(&Selector::Kind(ProfileKind::H265)), ["p4k"]);
    assert_eq!(pick(&Selector::Kind(ProfileKind::Mjpeg)), ["p360"]);
    let only264 = vec![profile("x", VideoEncoding::H264, 640, 480, 1)];
    let err = candidates(&only264, &Selector::Kind(ProfileKind::H265), Need::Stream).unwrap_err();
    assert!(matches!(err, SourceError::Declined(ref m) if m.contains("H.265") && m.contains('x')), "{err}");
}

#[test]
fn the_first_profile_with_a_video_is_the_default_not_the_first_of_the_list() {
    assert_eq!(pick(&Selector::First), ["p4k", "p1080", "p360"]);
}

#[test]
fn an_index_is_the_cameras_own_order_as_in_go2rtc_and_names_one_profile() {
    assert_eq!(pick(&Selector::Index(2)), ["p1080"]);
    let err = candidates(&camera(), &Selector::Index(0), Need::Stream).unwrap_err();
    assert!(matches!(err, SourceError::Declined(ref m) if m.contains("no video")), "{err}");
    let err = candidates(&camera(), &Selector::Index(9), Need::Stream).unwrap_err();
    assert!(matches!(err, SourceError::Declined(ref m) if m.contains("4 profile")), "{err}");
}

#[test]
fn a_token_survives_the_camera_reordering_its_profiles() {
    let chosen = Selector::Token("p1080".into());
    assert_eq!(pick(&chosen), ["p1080"]);
    let mut shuffled = camera();
    shuffled.reverse();
    assert_eq!(tokens(candidates(&shuffled, &chosen, Need::Stream).unwrap()), ["p1080"]);
    let by_index = Selector::Index(2);
    assert_eq!(tokens(candidates(&shuffled, &by_index, Need::Stream).unwrap()), ["p4k"], "an index follows the order");
}

#[test]
fn an_unknown_token_says_what_the_camera_has_and_nothing_hostile() {
    let mut cam = camera();
    cam.push(profile("evil\r\nX-Injected: 1\u{1b}[31m", VideoEncoding::H264, 1, 1, 1));
    let err = candidates(&cam, &Selector::Token("nope".into()), Need::Stream).unwrap_err().to_string();
    assert!(err.contains("p1080") && err.contains("p360"), "{err}");
    assert!(!err.chars().any(char::is_control), "{err:?}");
    let long = vec![profile(&"t".repeat(5000), VideoEncoding::H264, 1, 1, 1)];
    let err = candidates(&long, &Selector::Token("nope".into()), Need::Stream).unwrap_err().to_string();
    assert!(err.len() < 400, "{}", err.len());
}

#[test]
fn a_still_wants_a_video_source_not_an_encoder() {
    let still_only = Profile {
        token: "s".into(),
        video_source: Some(VideoSourceConfig {
            bounds: Some(Bounds { x: 0, y: 0, width: 1280, height: 720 }),
            ..VideoSourceConfig::default()
        }),
        ..Profile::default()
    };
    let cam = vec![still_only];
    assert!(candidates(&cam, &Selector::First, Need::Stream).is_err());
    assert_eq!(tokens(candidates(&cam, &Selector::First, Need::Snapshot).unwrap()), ["s"]);
    assert_eq!(tokens(candidates(&cam, &Selector::Kind(ProfileKind::Main), Need::Snapshot).unwrap()), ["s"]);
}

#[test]
fn a_camera_with_no_profile_is_declined() {
    assert!(matches!(candidates(&[], &Selector::First, Need::Stream), Err(SourceError::Declined(_))));
    let none = vec![Profile { token: "m".into(), ..Profile::default() }];
    assert!(matches!(candidates(&none, &Selector::First, Need::Stream), Err(SourceError::Declined(_))));
}

fn source(text: &str) -> SourceSpec {
    SourceSpec::parse(text).unwrap()
}

#[test]
fn all_profiles_makes_one_source_per_video_profile_in_the_cameras_order() {
    let spec = source("onvif://u:p@10.0.0.9:8000#profiles=all#timeout=20#backchannel");
    let made = expand(&spec, &camera()).unwrap();
    let texts: Vec<&str> = made.iter().map(SourceSpec::expose).collect();
    assert_eq!(
        texts,
        [
            "onvif://u:p@10.0.0.9:8000#timeout=20#backchannel#token=p4k",
            "onvif://u:p@10.0.0.9:8000#timeout=20#backchannel#token=p1080",
            "onvif://u:p@10.0.0.9:8000#timeout=20#backchannel#token=p360",
        ]
    );
    for made in &made {
        let target = OnvifTarget::parse(made).unwrap();
        assert!(!target.all_profiles);
        assert!(matches!(target.selector, Selector::Token(_)));
    }
}

#[test]
fn an_expanded_token_is_a_token_even_when_it_is_all_digits_or_odd() {
    let cam =
        vec![profile("1", VideoEncoding::H264, 640, 480, 1), profile("a b#c=d", VideoEncoding::H264, 320, 240, 1)];
    let made = expand(&source("onvif://10.0.0.9#profiles=all"), &cam).unwrap();
    let selectors: Vec<Selector> = made.iter().map(|s| OnvifTarget::parse(s).unwrap().selector).collect();
    assert_eq!(selectors, [Selector::Token("1".into()), Selector::Token("a b#c=d".into())]);
}

#[test]
fn all_profiles_is_capped_and_refuses_a_source_that_does_not_say_it() {
    let many: Vec<Profile> = (0..100).map(|i| profile(&format!("t{i}"), VideoEncoding::H264, 640, 480, 1)).collect();
    assert_eq!(expand(&source("onvif://10.0.0.9#profiles=all"), &many).unwrap().len(), MAX_EXPANDED);
    assert!(expand(&source("onvif://10.0.0.9"), &many).is_err());
    assert!(matches!(expand(&source("onvif://10.0.0.9#profiles=all"), &[]), Err(SourceError::Declined(_))));
}
