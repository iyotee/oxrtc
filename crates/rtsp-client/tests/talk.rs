//! A camera's speaker over RTSP (F12A3), on a camera of the ONVIF Streaming
//! Specification's 5.3.2.2 on a real loopback socket: what goes on the wire,
//! what a camera that answers otherwise does, and the core's conformance suite
//! on the real talker.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::camera::{demand, header};
use common::speaker::{Pool, pcma, speaker_of};
use common::speaker_camera::{Behaviour, Login, SpeakerCamera};
use common::{hub, retry_error};
use oxrtc_core::talk_testing::{conformance, eventually, frames};
use oxrtc_core::{
    CancellationToken, Codec, ConsumerTag, Stream, TalkError, TalkFormat, TalkLimits, TalkOpen, TalkWant,
};

fn open(stream: &Arc<Stream>) -> impl std::future::Future<Output = Result<oxrtc_core::TalkHandle, TalkError>> {
    let stream = stream.clone();
    async move { stream.open_talk(TalkWant::live(vec![pcma()]), ConsumerTag::new("test")).await }
}

/// A stream on the camera's URL. The hub that holds it is kept for the life of
/// the test process: a stream whose hub is gone has no speaker to reach.
fn stream_of(url: &str) -> Arc<Stream> {
    let hub: &'static _ = Box::leak(Box::new(hub(vec![])));
    hub.upsert("cam", &[url]).unwrap()
}

async fn formats_of(stream: &Arc<Stream>) -> Result<Vec<TalkFormat>, TalkError> {
    stream.talk_formats(CancellationToken::new()).await.remove(0).formats
}

#[tokio::test(flavor = "multi_thread")]
async fn the_core_conformance_suite_passes_on_the_rtsp_talker() {
    let pool = Pool::of(10).await;
    conformance(|| pool.take()).await;
}

#[tokio::test]
async fn the_speaker_line_is_asked_for_by_the_feature_tag_and_alone_is_set_up() {
    let camera = SpeakerCamera::start().await;
    let stream = stream_of(&camera.url("", ""));
    let handle = open(&stream).await.unwrap();
    for frame in frames(&pcma(), 3) {
        handle.send(frame).unwrap();
    }
    assert!(eventually(Duration::from_secs(5), || camera.packets().len() == 3).await);
    let tag = |request: &str| header(request, "Require").map(str::to_owned);
    let describes = camera.requests("DESCRIBE");
    assert_eq!(describes.len(), 1, "the line goes on with the session that asked what the camera takes: {describes:?}");
    assert!(describes.iter().all(|d| tag(d).as_deref() == Some("www.onvif.org/ver20/backchannel")));
    let setups = camera.requests("SETUP");
    assert_eq!(setups.len(), 1, "the camera's video is not set up: {setups:?}");
    assert!(setups[0].contains("trackID=1") && tag(&setups[0]).is_some(), "{}", setups[0]);
    assert!(setups[0].contains("RTP/AVP/TCP;unicast;interleaved="), "{}", setups[0]);
    let packets = camera.packets();
    assert!(packets.iter().all(|p| p.payload_type == 8 && p.ssrc == packets[0].ssrc));
    assert_eq!(packets.iter().map(|p| p.timestamp).collect::<Vec<_>>(), [0, 160, 320]);
    assert!(packets.windows(2).all(|w| w[1].sequence == w[0].sequence.wrapping_add(1)));
    assert!(packets.iter().all(|p| p.payload.len() == 160 && p.payload.iter().all(|b| *b == 0xd5)));
    drop(handle);
    assert!(eventually(Duration::from_secs(1), || !camera.requests("TEARDOWN").is_empty()).await);
}

#[tokio::test]
async fn a_camera_that_does_not_know_the_feature_has_no_speaker_and_is_not_dialled_again() {
    let camera = SpeakerCamera::start_with(Behaviour { refuse_require: true, ..Behaviour::default() }).await;
    let stream = stream_of(&camera.url("", ""));
    let Err(TalkError::NoSpeaker(why)) = formats_of(&stream).await else { panic!("not NoSpeaker") };
    assert!(why.contains("551"), "{why}");
    let dialled = camera.connections();
    for _ in 0..3 {
        assert!(matches!(open(&stream).await, Err(TalkError::NoSpeaker(_))));
    }
    assert_eq!(camera.connections(), dialled, "the camera is in the core's negative cache");
}

#[tokio::test]
async fn a_camera_that_chokes_on_the_tag_and_one_with_no_speaker_line_have_no_speaker() {
    let choking = SpeakerCamera::start_with(Behaviour { choke_on_require: true, ..Behaviour::default() }).await;
    assert!(matches!(formats_of(&stream_of(&choking.url("", ""))).await, Err(TalkError::NoSpeaker(_))));
    let mute = SpeakerCamera::start_with(Behaviour { speaker: false, ..Behaviour::default() }).await;
    let Err(TalkError::NoSpeaker(why)) = formats_of(&stream_of(&mute.url("", ""))).await else { panic!() };
    assert!(why.contains("sendonly"), "{why}");
}

#[tokio::test]
async fn a_source_that_says_backchannel_zero_is_never_asked() {
    let camera = SpeakerCamera::start().await;
    let stream = stream_of(&camera.url("", "#backchannel=0"));
    assert!(stream.talkers().is_empty());
    assert!(matches!(open(&stream).await, Err(TalkError::NoSpeaker(_))));
    assert_eq!(camera.connections(), 0, "nothing was dialled");
}

#[tokio::test]
async fn digest_and_basic_credentials_are_answered() {
    for login in [Login::Digest("admin", "s3cret"), Login::Basic("admin", "s3cret")] {
        let camera = SpeakerCamera::start_with(Behaviour { login: login.clone(), ..Behaviour::default() }).await;
        let stream = stream_of(&camera.url("admin:s3cret", ""));
        let handle = open(&stream).await.unwrap_or_else(|e| panic!("{login:?}: {e}"));
        handle.send(frames(&pcma(), 1).remove(0)).unwrap();
        assert!(eventually(Duration::from_secs(5), || camera.packets().len() == 1).await, "{login:?}");
    }
}

#[tokio::test]
async fn wrong_credentials_are_auth_and_the_camera_is_not_asked_again_for_a_while() {
    let camera =
        SpeakerCamera::start_with(Behaviour { login: Login::Digest("admin", "s3cret"), ..Behaviour::default() }).await;
    let stream = stream_of(&camera.url("admin:wrong-password", ""));
    let first = open(&stream).await;
    assert!(matches!(first, Err(TalkError::Auth)), "{first:?}");
    let asked = camera.connections();
    assert!(asked >= 1);
    for _ in 0..5 {
        let again = open(&stream).await;
        assert!(matches!(again, Err(TalkError::Auth)), "{again:?}");
        assert!(!again.unwrap_err().to_string().contains("wrong-password"));
    }
    assert_eq!(camera.connections(), asked, "a refused login is not repeated at every request");
}

#[tokio::test]
async fn the_reading_session_and_the_speaker_share_what_a_refused_login_costs() {
    // The speaker meets the refusal; the reading session, asked for a moment
    // later, does not dial the camera again.
    let camera =
        SpeakerCamera::start_with(Behaviour { login: Login::Basic("admin", "s3cret"), ..Behaviour::default() }).await;
    let stream = stream_of(&camera.url("admin:nope", ""));
    assert!(matches!(open(&stream).await, Err(TalkError::Auth)));
    let asked = camera.connections();
    let _viewer = demand(&stream);
    let error = retry_error(&stream, Duration::from_secs(5)).await;
    assert!(error.contains("authentication"), "{error}");
    assert_eq!(camera.connections(), asked, "one refusal shut the camera for both sessions");
}

#[tokio::test]
async fn a_session_limit_is_busy_whatever_the_status_the_camera_uses() {
    for status in [453, 461] {
        let camera = SpeakerCamera::start_with(Behaviour { setup_status: Some(status), ..Behaviour::default() }).await;
        let stream = stream_of(&camera.url("", ""));
        let Err(TalkError::Busy(why)) = open(&stream).await else { panic!("{status}") };
        assert!(why.contains(&status.to_string()), "{why}");
        assert!(eventually(Duration::from_secs(1), || camera.open() == 0).await);
    }
}

#[tokio::test]
async fn the_first_format_of_a_line_is_the_one_listed_and_the_source_can_narrow_it() {
    let two = Behaviour { formats: vec!["0 PCMU/8000", "8 PCMA/8000"], ..Behaviour::default() };
    let camera = SpeakerCamera::start_with(two).await;
    let formats = formats_of(&stream_of(&camera.url("", ""))).await.unwrap();
    assert_eq!(formats.iter().map(TalkFormat::name).collect::<Vec<_>>(), ["pcmu/8000"], "retina describes the first");
    let only = formats_of(&stream_of(&camera.url("", "#talk_format=pcmu/8000"))).await.unwrap();
    assert_eq!(only.len(), 1);
    let Err(TalkError::NoSpeaker(why)) = formats_of(&stream_of(&camera.url("", "#talk_format=opus/48000/2"))).await
    else {
        panic!("not NoSpeaker")
    };
    assert!(why.contains("#talk_format"), "{why}");
}

#[tokio::test]
async fn the_formats_of_the_camera_are_the_cores_codecs() {
    for (offered, name, codec) in [
        ("8 PCMA/8000", "pcma/8000", Codec::Pcma),
        ("0 PCMU/8000", "pcmu/8000", Codec::Pcmu),
        ("9 G722/8000", "g722/8000", Codec::G722),
        ("97 G726-32/8000", "g726/8000", Codec::G726),
        ("111 opus/48000/2", "opus/48000/2", Codec::Opus),
    ] {
        let camera = SpeakerCamera::start_with(Behaviour { formats: vec![offered], ..Behaviour::default() }).await;
        let formats = formats_of(&stream_of(&camera.url("", ""))).await.unwrap_or_else(|e| panic!("{offered}: {e}"));
        assert_eq!((formats[0].name(), formats[0].codec), (name.to_owned(), codec), "{offered}");
    }
}

#[tokio::test]
async fn a_camera_that_never_answers_its_setup_is_waited_for_the_talk_timeout_and_no_longer() {
    let camera = SpeakerCamera::start().await;
    let (_hub, talker) = speaker_of(&camera.url("", "#talk_timeout=1"));
    camera.hang_next_setup();
    let open = oxrtc_core::TalkOpen::standalone(oxrtc_core::TalkLimits::default().queue, CancellationToken::new());
    let started = tokio::time::Instant::now();
    let Err(TalkError::Unreachable(why)) = talker.open(pcma(), open).await else { panic!("not Unreachable") };
    assert!(why.contains("SETUP") && why.contains("1 s"), "{why}");
    assert!(started.elapsed() < Duration::from_secs(4));
    assert!(eventually(Duration::from_secs(1), || camera.open() == 0).await, "nothing is left open");
}

#[tokio::test]
async fn the_speaker_never_disturbs_the_camera_s_reading_connection_count() {
    // The question and the line that follows it are one connection; nothing
    // else is dialled, and no session stays open after the line.
    let camera = SpeakerCamera::start().await;
    let stream = stream_of(&camera.url("", ""));
    let handle = open(&stream).await.unwrap();
    assert_eq!(camera.connections(), 1);
    drop(handle);
    assert!(eventually(Duration::from_secs(1), || camera.open() == 0).await);
}

#[tokio::test]
async fn a_line_dials_again_when_the_question_s_session_is_gone() {
    let camera = SpeakerCamera::start().await;
    let (_hub, talker) = speaker_of(&camera.url("", ""));
    let line = async || {
        let open = TalkOpen::standalone(TalkLimits::default().queue, CancellationToken::new());
        talker.open(pcma(), open).await.unwrap()
    };
    // The camera closed it in the meantime.
    talker.formats(CancellationToken::new()).await.unwrap();
    camera.hang_up();
    let first = line().await;
    assert_eq!((camera.connections(), camera.started()), (2, 1), "a session of the line's own");
    // A question with no line behind it holds the camera a quarter of a second.
    talker.formats(CancellationToken::new()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(600)).await;
    let _second = line().await;
    assert_eq!((camera.connections(), camera.started()), (4, 2));
    drop(first);
}

#[tokio::test]
async fn the_query_of_the_url_is_on_the_wire_as_go2rtc_servers_want_it() {
    // go2rtc's server offers its speaker to `?backchannel=1`, not to the tag.
    let camera = SpeakerCamera::start().await;
    let stream = stream_of(&format!("{}?backchannel=1", camera.url("", "")));
    formats_of(&stream).await.unwrap();
    let describe = &camera.requests("DESCRIBE")[0];
    assert!(
        describe.starts_with(&format!("DESCRIBE rtsp://127.0.0.1:{}/cam?backchannel=1 RTSP/1.0", camera.port)),
        "{describe}"
    );
}
