//! An H.265 camera to a browser that offers no H.265 (Edge, Firefox; D57),
//! without a browser: a str0m client offers H.264 and Opus alone, as Edge 158
//! does, to a stream of one H.265 camera with sound. The hub makes the
//! camera's H.264 transcode on demand (a fake source here; FFmpeg on the
//! real path, `apps/oxrtc/tests/h265_to_h264.rs`): the viewer gets the
//! picture in H.264 and the camera's own sound, two viewers share one
//! transcode, a viewer that offers the camera's H.265 never starts it, and
//! with the transcode off the viewer gets the sound alone, as before.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::*;
use oxrtc_core::{Codec, Hub, Stream, TrackInfo};
use str0m::format::Codec as RtcCodec;
use str0m::media::MediaKind as RtcKind;

const WAIT: Duration = Duration::from_secs(10);

fn fake_transcode(_stream: &str, _camera: Option<&TrackInfo>) -> Option<String> {
    Some("fake:transcode".to_owned())
}

/// A stream of one H.265 camera with Opus sound, and its hub (a stream
/// holds it weakly), which makes the transcode when `transcode`.
fn camera(transcode: bool) -> (Arc<Hub>, Arc<Stream>) {
    let (h265_params, h265) = synthetic_h265();
    let (h264_params, h264) = synthetic_h264();
    let picture = Script {
        declared: None,
        tracks: Some(vec![TrackInfo::video(Codec::H264).with_params(h264_params)]),
        frames: h264,
        interval: Duration::from_millis(40),
    };
    let factory = FakeFactory::default()
        .with("camera", av_script(Codec::H265, h265_params, h265, true))
        .with("transcode", picture);
    let hub = hub(factory);
    if transcode {
        hub.set_h264_transcode(fake_transcode);
    }
    let stream = hub.upsert("camera_1", &["fake:camera"]).unwrap();
    (hub, stream)
}

/// Frames the transcode ever published and who holds it now; `None` before
/// it was ever made.
fn transcode_use(stream: &Stream) -> Option<(u64, usize)> {
    let snapshot = stream.snapshot();
    snapshot.sources.iter().find(|s| s.url.contains("transcode")).map(|s| (s.frames, s.demand))
}

/// The viewer connects; its video frames are H.264 and its sound comes.
async fn assert_h264_and_sound(client: &mut Client) {
    assert_eq!(client.wait_for(WAIT, |e| *e == ClientEvent::Connected).await, Some(ClientEvent::Connected));
    for _ in 0..5 {
        let got = client.wait_for(WAIT, |e| matches!(e, ClientEvent::Media { kind: RtcKind::Video, .. })).await;
        let Some(ClientEvent::Media { codec, .. }) = got else { panic!("no video arrived") };
        assert_eq!(codec, RtcCodec::H264);
    }
    let sound = client.wait_for(WAIT, |e| matches!(e, ClientEvent::Media { kind: RtcKind::Audio, .. })).await;
    assert!(matches!(sound, Some(ClientEvent::Media { codec: RtcCodec::Opus, .. })), "{sound:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_offer_without_h265_gets_the_camera_in_h264_with_its_sound_one_transcode_for_two() {
    let (_hub, stream) = camera(true);
    let server = server(4, Duration::from_secs(10), WAIT).await;
    let mut first = connect(&server, stream.clone(), browser(false)).await.unwrap();
    assert_h264_and_sound(&mut first).await;
    let mut second = connect(&server, stream.clone(), browser(false)).await.unwrap();
    assert_h264_and_sound(&mut second).await;
    let (frames, demand) = transcode_use(&stream).unwrap();
    assert!(frames > 0 && demand == 2, "one transcode for both viewers: {frames} frames, demand {demand}");
    let listing = stream.snapshot();
    assert_eq!(listing.sources.len(), 2, "the camera and its transcode, the sound not shown twice: {listing:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_offer_of_the_camera_s_h265_never_starts_the_transcode() {
    let (_hub, stream) = camera(true);
    let server = server(4, Duration::from_secs(10), WAIT).await;
    let mut viewer = connect(&server, stream.clone(), browser(true)).await.unwrap();
    assert_eq!(viewer.wait_for(WAIT, |e| *e == ClientEvent::Connected).await, Some(ClientEvent::Connected));
    let got = viewer.wait_for(WAIT, |e| matches!(e, ClientEvent::Media { kind: RtcKind::Video, .. })).await;
    assert!(matches!(got, Some(ClientEvent::Media { codec: RtcCodec::H265, .. })), "{got:?}");
    assert_eq!(transcode_use(&stream), None, "never made");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn with_the_transcode_off_an_offer_without_h265_gets_the_sound_alone() {
    let (_hub, stream) = camera(false);
    let server = server(4, Duration::from_secs(10), WAIT).await;
    let mut viewer = connect(&server, stream.clone(), browser(false)).await.unwrap();
    assert_eq!(viewer.wait_for(WAIT, |e| *e == ClientEvent::Connected).await, Some(ClientEvent::Connected));
    let sound = viewer.wait_for(WAIT, |e| matches!(e, ClientEvent::Media { kind: RtcKind::Audio, .. })).await;
    assert!(sound.is_some(), "the sound comes");
    let picture =
        viewer.wait_for(Duration::from_secs(2), |e| matches!(e, ClientEvent::Media { kind: RtcKind::Video, .. })).await;
    assert!(picture.is_none(), "no picture: {picture:?}");
    assert_eq!(transcode_use(&stream), None);
}
