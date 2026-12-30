//! An H.265 camera's picture encoded in H.264 for a reader that cannot
//! decode it (D57): a reader that lists no H.265 (a WebRTC browser without
//! it), or whose H.265 does not take the camera's profile, gets the stream's
//! transcode, made on demand as a derived stream, its sound read from the
//! camera itself; one transcode for every such reader, stopped after its
//! grace; none for a reader that takes the camera, none when the hub makes
//! none (the sound alone, or the camera's H.265, as before). Fake sources.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use common::{FakeFactory, Script, hub_with, limits};
use oxrtc_core::h264_transcode::{self, DERIVED_KEY};
use oxrtc_core::h265_receiver::HevcReceiver;
use oxrtc_core::video_fallback::{self, Taken, Untaken};
use oxrtc_core::video_receiver::VideoReceivers;
use oxrtc_core::{Codec, CodecParams, ConsumerTag, Hub, MediaKind, MediaWant, Stream, SubscribeError, TrackInfo, Want};

/// libx265's SPS of a Main stream at level 4 (Main 10 compatible).
const MAIN_L4: &str = "420101016000000300900000030000030078a003c08010e596566924caf0168080000003008000000c84";
/// libx265's Main 10 at level 2.1.
const MAIN10_L21: &str = "42010102200000030090000003000003003fa005020169365959a4932bc05a020000030002000003003210";

fn hex(s: &str) -> Bytes {
    Bytes::from((0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect::<Vec<u8>>())
}

/// An H.265 camera, with A-law sound when `sound`.
fn camera_script(sps: &str, sound: bool) -> Script {
    let params = CodecParams::H265 {
        vps: Bytes::from_static(&[0x40, 0x01]),
        sps: hex(sps),
        pps: Bytes::from_static(&[0x44, 0x01]),
    };
    let mut tracks = vec![TrackInfo::video(Codec::H265).with_params(params)];
    let mut frames = Script::gop(50);
    if sound {
        tracks.push(TrackInfo::audio(Codec::Pcma, 8000, 1));
        frames = (0..200).map(|i| if i % 2 == 0 { (0, i % 100 == 0) } else { (1, true) }).collect();
    }
    Script { tracks, frames, ..Script::video(Codec::H265, Vec::new()) }
}

fn transcode_script() -> Script {
    Script { transcodes: true, ..Script::video(Codec::H264, Script::gop(50)) }
}

/// The transcode, made only knowing the camera's picture: given no H.265
/// track with its parameter sets, a source no factory knows (and no
/// transcode), so that every test below proves the camera reaches it.
fn fake_transcode(_stream: &str, camera: Option<&TrackInfo>) -> Option<String> {
    let known = camera.is_some_and(|t| {
        t.codec == Codec::H265 && matches!(&t.params, CodecParams::H265 { sps, .. } if !sps.is_empty())
    });
    Some(if known { "fake:transcode" } else { "fake:no_camera" }.to_owned())
}

/// The camera's stream (its hub held: a stream only holds it weakly), the
/// camera and the transcode.
type Rig = ((Arc<Hub>, Arc<Stream>), Arc<common::Fake>, Arc<common::Fake>);

/// A stream of one H.265 camera; its hub makes the transcode when
/// `transcode` (the fake `transcode` source, whose runs are returned).
fn camera(sps: &str, sound: bool, transcode: bool) -> Rig {
    let factory = Arc::new(FakeFactory::default());
    let cam = factory.add("camera", camera_script(sps, sound));
    let h264 = factory.add("transcode", transcode_script());
    let hub = hub_with(factory, limits());
    if transcode {
        assert!(hub.set_h264_transcode(fake_transcode));
        assert!(!hub.set_h264_transcode(fake_transcode), "set once");
    }
    let stream = hub.upsert("camera_1", &["fake:camera"]).unwrap();
    ((hub, stream), cam, h264)
}

/// What a browser that offers no H.265 asks: H.264 and its sounds.
fn no_h265() -> Want {
    Want::preferred(&[Codec::H264, Codec::Opus, Codec::Pcma, Codec::Pcmu])
}

fn with_h265() -> Want {
    Want::preferred(&[Codec::H265, Codec::H264, Codec::Opus, Codec::Pcma, Codec::Pcmu])
}

fn main_only() -> Vec<HevcReceiver> {
    vec![HevcReceiver::from_codec_string("hvc1.1.6.L153.B0").unwrap()]
}

fn codecs(taken: &Taken) -> Vec<(MediaKind, Codec)> {
    taken.tracks.iter().map(|t| (t.kind, t.codec)).collect()
}

async fn webrtc(stream: &Arc<Stream>, want: &Want, receivers: &[HevcReceiver]) -> Taken {
    let receivers = VideoReceivers::hevc(receivers.to_vec());
    video_fallback::subscribe(stream, want, Some(&receivers), ConsumerTag::new("webrtc")).await.unwrap()
}

#[tokio::test(start_paused = true)]
async fn a_reader_without_h265_gets_the_transcode_with_the_camera_s_own_sound() {
    let ((_hub, stream), cam, transcode) = camera(MAIN_L4, true, true);
    let taken = webrtc(&stream, &no_h265(), &[]).await;
    assert_eq!(codecs(&taken), vec![(MediaKind::Video, Codec::H264), (MediaKind::Audio, Codec::Pcma)]);
    assert!(taken.transcoded);
    assert_eq!(taken.passed_over, Some(Codec::H265), "the camera it stands for");
    assert_eq!((transcode.runs(), cam.runs()), (1, 1), "one camera, one transcode");

    // A second such reader shares it; both are listed on the camera's stream,
    // with the transcode as a derived source and the sound not shown twice.
    let second = webrtc(&stream, &no_h265(), &[]).await;
    assert!(second.transcoded);
    assert_eq!((transcode.runs(), transcode.active()), (1, 1), "one transcode for every reader");
    let listing = stream.snapshot();
    let urls: Vec<&str> = listing.sources.iter().map(|s| s.url.as_str()).collect();
    assert_eq!(urls, vec!["fake:camera", "fake:transcode"], "{listing:?}");
    assert_eq!(listing.consumers.iter().filter(|c| c.kind == "webrtc").count(), 2, "{listing:?}");

    // Stopped after its grace once both have gone; the camera after its own.
    drop((taken, second));
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!((transcode.active(), cam.active()), (0, 0));
}

#[tokio::test(start_paused = true)]
async fn a_reader_of_the_picture_alone_without_h265_gets_the_transcode() {
    // Nothing the reader takes, not even a sound: the stream refuses the wish
    // itself, and the transcode still answers.
    let ((_hub, stream), _, transcode) = camera(MAIN_L4, false, true);
    let want = Want { video: MediaWant::OneOf(vec![Codec::H264]), audio: MediaWant::Skip, ..Want::default() };
    let taken = webrtc(&stream, &want, &[]).await;
    assert_eq!(codecs(&taken), vec![(MediaKind::Video, Codec::H264)]);
    assert_eq!(transcode.runs(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_camera_the_reader_does_not_take_gets_the_transcode_and_one_it_takes_never_does() {
    let ((_hub, stream), _, transcode) = camera(MAIN10_L21, true, true);
    let taken = webrtc(&stream, &with_h265(), &main_only()).await;
    assert_eq!(codecs(&taken)[0], (MediaKind::Video, Codec::H264));
    assert!(taken.transcoded);
    assert_eq!(taken.passed_over, Some(Codec::H265));
    drop(taken);

    let ((_hub, stream), _, transcode_main) = camera(MAIN_L4, true, true);
    let taken = webrtc(&stream, &with_h265(), &main_only()).await;
    assert_eq!(codecs(&taken)[0], (MediaKind::Video, Codec::H265));
    assert!(!taken.transcoded && taken.passed_over.is_none());
    assert_eq!(transcode_main.runs(), 0, "a camera the reader takes starts no transcode");
    assert_eq!(transcode.runs(), 1);
}

#[tokio::test(start_paused = true)]
async fn with_the_transcode_off_a_reader_gets_what_it_got_before() {
    let ((_hub, stream), _, transcode) = camera(MAIN_L4, true, false);
    let taken = webrtc(&stream, &no_h265(), &[]).await;
    assert_eq!(codecs(&taken), vec![(MediaKind::Audio, Codec::Pcma)], "the sound alone");
    assert!(!taken.transcoded);
    let want = Want { video: MediaWant::OneOf(vec![Codec::H264]), audio: MediaWant::Skip, ..Want::default() };
    let refused =
        video_fallback::subscribe(&stream, &want, Some(&VideoReceivers::default()), ConsumerTag::new("webrtc")).await;
    assert!(matches!(refused, Err(Untaken::Subscribe(SubscribeError::NoMatchingSource))), "{refused:?}");
    drop(taken);

    let ((_hub, stream), _, _) = camera(MAIN10_L21, true, false);
    let taken = webrtc(&stream, &with_h265(), &main_only()).await;
    assert_eq!(codecs(&taken)[0], (MediaKind::Video, Codec::H265), "the camera's H.265 anyway");
    assert_eq!(transcode.runs(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_reader_that_says_nothing_or_takes_any_picture_is_not_transcoded_for() {
    let ((_hub, stream), _, transcode) = camera(MAIN10_L21, true, true);
    let taken = video_fallback::subscribe(&stream, &with_h265(), None, ConsumerTag::new("mp4")).await.unwrap();
    assert_eq!(codecs(&taken)[0], (MediaKind::Video, Codec::H265));
    let any = Want { video: MediaWant::Any, audio: MediaWant::Skip, ..Want::default() };
    let taken = webrtc(&stream, &any, &main_only()).await;
    assert_eq!(codecs(&taken)[0], (MediaKind::Video, Codec::H265));
    assert_eq!(transcode.runs(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_reader_that_says_nothing_but_asks_for_h264_gets_the_transcode() {
    // stream.mp4 and stream.ts name no decoder; their own video=h264 leaves out the H.265.
    let ((_hub, stream), _, transcode) = camera(MAIN_L4, true, true);
    let picture_alone = Want { video: MediaWant::OneOf(vec![Codec::H264]), audio: MediaWant::Skip, ..Want::default() };
    let taken = video_fallback::subscribe(&stream, &picture_alone, None, ConsumerTag::new("ts")).await.unwrap();
    assert_eq!(codecs(&taken)[0], (MediaKind::Video, Codec::H264));
    assert!(taken.transcoded);
    assert_eq!(transcode.runs(), 1);
    // With the camera's sound wanted too, the picture still comes (not the sound alone).
    let with_sound = Want { video: MediaWant::OneOf(vec![Codec::H264]), audio: MediaWant::Any, ..Want::default() };
    let taken = video_fallback::subscribe(&stream, &with_sound, None, ConsumerTag::new("ts")).await.unwrap();
    assert_eq!(codecs(&taken), vec![(MediaKind::Video, Codec::H264), (MediaKind::Audio, Codec::Pcma)]);
    assert_eq!(transcode.runs(), 1, "one transcode for both");
}

#[tokio::test(start_paused = true)]
async fn a_reader_that_says_nothing_gets_no_transcode_when_it_is_off() {
    let ((_hub, stream), _, transcode) = camera(MAIN_L4, true, false);
    let picture_alone = Want { video: MediaWant::OneOf(vec![Codec::H264]), audio: MediaWant::Skip, ..Want::default() };
    assert!(video_fallback::subscribe(&stream, &picture_alone, None, ConsumerTag::new("ts")).await.is_err());
    assert_eq!(transcode.runs(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_transcode_that_fails_leaves_the_reader_the_sound() {
    let ((_hub, stream), _, transcode) = camera(MAIN_L4, true, true);
    transcode.set_down(true);
    let taken = webrtc(&stream, &no_h265(), &[]).await;
    assert_eq!(codecs(&taken), vec![(MediaKind::Audio, Codec::Pcma)], "the sound, as without the transcode");
    assert!(!taken.transcoded);
    assert!(transcode.runs() >= 1);
}

#[tokio::test(start_paused = true)]
async fn a_stream_with_no_h265_picture_is_not_transcoded_for() {
    // A camera of sound alone: a reader of H.264 gets its sound, no transcode.
    let factory = Arc::new(FakeFactory::default());
    let sound = Script {
        tracks: vec![TrackInfo::audio(Codec::Pcma, 8000, 1)],
        frames: (0..100).map(|_| (0, true)).collect(),
        ..Script::video(Codec::H264, Vec::new())
    };
    factory.add("mic", sound);
    let transcode = factory.add("transcode", transcode_script());
    let hub = hub_with(factory, limits());
    hub.set_h264_transcode(fake_transcode);
    let stream = hub.upsert("mic_1", &["fake:mic"]).unwrap();
    let taken = webrtc(&stream, &no_h265(), &[]).await;
    assert_eq!(codecs(&taken), vec![(MediaKind::Audio, Codec::Pcma)]);
    assert_eq!(transcode.runs(), 0);
}

#[test]
fn the_transcode_reads_the_stream_s_own_sound_then_its_picture() {
    assert_eq!(
        h264_transcode::sources("camera_1", fake_transcode, camera_script(MAIN_L4, false).tracks.first()),
        Some(["stream:camera_1?audio".to_owned(), "fake:transcode".to_owned()])
    );
    assert_eq!(h264_transcode::sources("camera_1", fake_transcode, None).unwrap()[1], "fake:no_camera");
    assert_eq!(DERIVED_KEY, "h264");
}
