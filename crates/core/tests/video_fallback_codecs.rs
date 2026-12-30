//! CDC5: every picture a reader cannot decode, not H.265 alone, is given it in
//! H.264: a codec its wish does not name (Motion JPEG, VP8, VP9, AV1, MPEG-4,
//! MPEG-2) and a VP9 or AV1 profile it does not list. Fake sources.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;

use common::{Fake, FakeFactory, Script, hub_with, limits};
use oxrtc_core::video_fallback::{self, TRANSCODED, Taken};
use oxrtc_core::video_receiver::VideoReceivers;
use oxrtc_core::{Codec, CodecParams, ConsumerTag, Hub, MediaKind, MediaWant, Stream, Subsampling, TrackInfo, Want};

fn script(track: TrackInfo) -> Script {
    let codec = track.codec;
    Script { tracks: vec![track], ..Script::video(codec, Script::gop(50)) }
}

fn vp9(profile: u8) -> TrackInfo {
    TrackInfo::video(Codec::Vp9).with_params(CodecParams::Vp9 {
        profile,
        bit_depth: if profile >= 2 { 10 } else { 8 },
        subsampling: Subsampling::Yuv420,
        width: 1280,
        height: 720,
    })
}

/// Names the source for every codec but VP8, as an application whose relay
/// cannot serve VP8 would.
fn transcode(_stream: &str, camera: Option<&TrackInfo>) -> Option<String> {
    camera.is_some_and(|t| t.codec != Codec::Vp8).then(|| "fake:transcode".to_owned())
}

struct Rig {
    _hub: Arc<Hub>,
    stream: Arc<Stream>,
    transcode: Arc<Fake>,
}

fn rig(camera: TrackInfo) -> Rig {
    let factory = Arc::new(FakeFactory::default());
    factory.add("camera", script(camera));
    let made = factory.add("transcode", script(TrackInfo::video(Codec::H264)));
    let hub = hub_with(factory, limits());
    assert!(hub.set_h264_transcode(transcode));
    let stream = hub.upsert("camera_1", &["fake:camera"]).unwrap();
    Rig { _hub: hub, stream, transcode: made }
}

fn browser(codecs: &[Codec]) -> Want {
    Want { video: MediaWant::OneOf(codecs.to_vec()), audio: MediaWant::Skip, ..Want::default() }
}

async fn take(rig: &Rig, want: &Want, receivers: Option<&VideoReceivers>) -> Option<Taken> {
    video_fallback::subscribe(&rig.stream, want, receivers, ConsumerTag::new("webrtc")).await.ok()
}

fn picture(taken: &Taken) -> Codec {
    taken.tracks.iter().find(|t| t.kind == MediaKind::Video).unwrap().codec
}

#[tokio::test(start_paused = true)]
async fn a_reader_of_h264_gets_every_other_picture_codec_in_h264() {
    for codec in TRANSCODED.iter().copied().filter(|c| *c != Codec::Vp8) {
        let rig = rig(TrackInfo::video(codec));
        let taken = take(&rig, &browser(&[Codec::H264]), Some(&VideoReceivers::default())).await.unwrap();
        assert_eq!((picture(&taken), taken.transcoded, taken.passed_over), (Codec::H264, true, Some(codec)));
        assert_eq!(rig.transcode.runs(), 1, "{codec:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_reader_that_names_the_camera_s_codec_is_sent_the_camera() {
    let rig = rig(TrackInfo::video(Codec::Jpeg));
    let taken = take(&rig, &browser(&[Codec::Jpeg, Codec::H264]), None).await.unwrap();
    assert_eq!((picture(&taken), taken.transcoded), (Codec::Jpeg, false));
    let any = take(&rig, &Want::all(), None).await.unwrap();
    assert_eq!(picture(&any), Codec::Jpeg);
    assert_eq!(rig.transcode.runs(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_vp9_profile_the_reader_does_not_list_is_transcoded() {
    let rig = rig(vp9(2));
    let mut receivers = VideoReceivers::default();
    receivers.add_vp9(0);
    let want = browser(&[Codec::Vp9, Codec::H264]);
    let taken = take(&rig, &want, Some(&receivers)).await.unwrap();
    assert_eq!((picture(&taken), taken.passed_over), (Codec::H264, Some(Codec::Vp9)));
    drop(taken);
    receivers.add_vp9(2);
    let direct = take(&rig, &want, Some(&receivers)).await.unwrap();
    assert_eq!((picture(&direct), direct.transcoded), (Codec::Vp9, false));
    assert_eq!(rig.transcode.runs(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_reader_that_takes_no_h264_starts_no_transcode() {
    let rig = rig(TrackInfo::video(Codec::Jpeg));
    assert!(take(&rig, &browser(&[Codec::H265]), None).await.is_none());
    assert_eq!(rig.transcode.runs(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_codec_the_application_cannot_transcode_is_left_as_before() {
    let rig = rig(TrackInfo::video(Codec::Vp8));
    assert!(take(&rig, &browser(&[Codec::H264]), None).await.is_none(), "no picture, and no hang");
    assert_eq!(rig.transcode.runs(), 0);
}

#[tokio::test(start_paused = true)]
async fn an_unreachable_camera_is_not_asked_twice_and_starts_no_transcode() {
    let factory = Arc::new(FakeFactory::default());
    let camera = factory.add("camera", script(TrackInfo::video(Codec::Jpeg)));
    camera.set_down(true);
    let made = factory.add("transcode", script(TrackInfo::video(Codec::H264)));
    let hub = hub_with(factory, limits());
    assert!(hub.set_h264_transcode(transcode));
    let stream = hub.upsert("camera_1", &["fake:camera"]).unwrap();
    let dead = Rig { _hub: hub, stream, transcode: made };
    let want = browser(&[Codec::H264]);
    let started = tokio::time::Instant::now();
    assert!(take(&dead, &want, None).await.is_none());
    assert!(started.elapsed() < limits().probe_timeout * 2, "waited twice: {:?}", started.elapsed());
    assert_eq!(dead.transcode.runs(), 0);
}

#[tokio::test(start_paused = true)]
async fn two_readers_share_one_transcode() {
    let rig = rig(TrackInfo::video(Codec::Mpeg4Video));
    let want = browser(&[Codec::H264]);
    let first = take(&rig, &want, None).await.unwrap();
    let second = take(&rig, &want, None).await.unwrap();
    assert!(first.transcoded && second.transcoded);
    assert_eq!(rig.transcode.runs(), 1);
}
