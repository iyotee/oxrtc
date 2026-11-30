//! The pace of a coded camera's pictures in `DESCRIBE` (`a=framerate`), and
//! the one reader whose answer waits for it: one of the server's own
//! transcodes, whose FFmpeg encodes at the rate the answer says (W4 review,
//! D36). The owner's H.265 cameras say no rate in their parameter sets: read
//! without FFmpeg's guess and without this line, their transcode was encoded
//! as 90000 pictures a second, at half the bits.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use common::tools::{encode, ffmpeg, ffprobe, run};
use common::{Client, Clip, Factory, Running, config, hub, start};
use oxrtc_core::{Codec, Frame, MediaKind};
use oxrtc_rtsp_server::RtspServerConfig;

/// What the `ffmpeg:` driver writes in the URL of a stream it reads by name.
const TRANSCODE: &str = "cam?video&source=ffmpeg:cam%23video%3Dh264&queue=live";

/// A server whose stream `cam` replays `clip`, nothing reading it yet.
async fn camera(clip: Clip) -> Running {
    let factory = Arc::new(Factory::default());
    factory.clip("cam", clip);
    let hub = hub(factory);
    hub.upsert("cam", &["clip:cam"]).unwrap();
    start(hub, config()).await
}

/// The `DESCRIBE` of `path` on a connection of its own, and how long it took.
async fn described(server: &Running, path: &str) -> (String, Duration) {
    let mut client = Client::connect(server.addr).await;
    let started = Instant::now();
    let answer = client.request("DESCRIBE", &server.url(path), &["Accept: application/sdp"], "").await.unwrap();
    (answer.body, started.elapsed())
}

fn rate_said(sdp: &str) -> Option<f64> {
    sdp.lines().find_map(|line| line.strip_prefix("a=framerate:")).and_then(|rate| rate.trim().parse().ok())
}

/// Ten pictures a second of tiny H.264, as a camera nothing reads yet.
fn ten_a_second() -> Clip {
    Clip { fps: 10, ..Clip::synthetic() }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_first_transcode_of_a_camera_is_answered_once_its_pace_is_known() {
    let server = camera(ten_a_second()).await;
    let (sdp, took) = described(&server, TRANSCODE).await;
    let said = rate_said(&sdp).unwrap_or_else(|| panic!("no rate said to the transcode: {sdp}"));
    assert!((said - 10.0).abs() < 0.05, "{sdp}");
    // Three gaps of 100 ms after the first picture, not FFmpeg's twenty.
    assert!(took >= Duration::from_millis(250) && took < Duration::from_secs(2), "{took:?}");
    // The pace is known from then on: the next transcode does not wait.
    let (sdp, took) = described(&server, TRANSCODE).await;
    assert!(rate_said(&sdp).is_some_and(|r| (r - 10.0).abs() < 0.05), "{sdp}");
    assert!(took < Duration::from_millis(200), "{took:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reader_that_is_no_transcode_is_answered_at_once() {
    let server = camera(ten_a_second()).await;
    let (sdp, took) = described(&server, "cam?video").await;
    assert!(sdp.contains("m=video") && rate_said(&sdp).is_none(), "the pace is not known yet: {sdp}");
    assert!(took < Duration::from_millis(250), "{took:?}");
    // A transcode that asks for the sound alone waits for no picture.
    let server = camera(ten_a_second()).await;
    let (sdp, took) = described(&server, "cam?audio&source=ffmpeg:cam%23audio%3Dopus").await;
    assert!(sdp.contains("m=audio") && !sdp.contains("m=video"), "{sdp}");
    assert!(took < Duration::from_millis(250), "{took:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_transcode_of_a_camera_that_shows_no_pace_is_answered_after_the_wait() {
    // One picture, then nothing: the answer is held four seconds, no longer.
    let factory = Arc::new(Factory::default());
    let mut sinks = factory.handoff("cam", vec![(MediaKind::Video, Codec::H264)]);
    let hub = hub(factory);
    hub.upsert("cam", &["handoff:cam"]).unwrap();
    let server = start(hub, config()).await;
    let publisher = tokio::spawn(async move {
        let sink = sinks.recv().await.unwrap();
        sink.set_tracks(Clip::synthetic().tracks[..1].to_vec()).unwrap();
        sink.publish(Frame::new(0, 0, true, Bytes::from_static(&[0, 0, 0, 2, 0x65, 0x88]))).unwrap();
        sink
    });
    let (sdp, took) = described(&server, TRANSCODE).await;
    assert!(sdp.contains("m=video") && rate_said(&sdp).is_none(), "{sdp}");
    // Four seconds from the request: FFmpeg's five, a second kept back.
    assert!(took >= Duration::from_millis(3900) && took < Duration::from_secs(5), "{took:?}");
    drop(publisher.await.unwrap());
}

/// A stream `cam` whose camera answers after `start` and then shows one
/// picture, no pace: what a transcode's answer would be held four seconds
/// for.
async fn slow_to_start(start: Duration) -> (Running, tokio::task::JoinHandle<()>) {
    slow_to_start_on(start, config()).await
}

/// The same, on a server of `config`.
async fn slow_to_start_on(start: Duration, config: RtspServerConfig) -> (Running, tokio::task::JoinHandle<()>) {
    let factory = Arc::new(Factory::default());
    let mut sinks = factory.handoff("cam", vec![(MediaKind::Video, Codec::H264)]);
    let hub = hub(factory);
    hub.upsert("cam", &["handoff:cam"]).unwrap();
    let server = start_server(hub, config).await;
    let publisher = tokio::spawn(async move {
        let sink = sinks.recv().await.unwrap();
        tokio::time::sleep(start).await;
        sink.set_tracks(Clip::synthetic().tracks[..1].to_vec()).unwrap();
        sink.publish(Frame::new(0, 0, true, Bytes::from_static(&[0, 0, 0, 2, 0x65, 0x88]))).unwrap();
        // The source runs for as long as the test reads it.
        tokio::time::sleep(Duration::from_secs(30)).await;
        drop(sink);
    });
    (server, publisher)
}

/// `start`, where a `start` of its own names how long the camera takes.
async fn start_server(hub: Arc<oxrtc_core::Hub>, config: RtspServerConfig) -> Running {
    start(hub, config).await
}

/// The answer is the reader's to wait for, and the source's start is part of
/// its wait. FFmpeg gives up on an input after 5 s (its socket timeout,
/// unless the source says `#timeout=`): a camera that took 2.5 s to answer
/// had its transcode's answer held to 6.5 s, FFmpeg left with "Invalid data
/// found when processing input" and the viewer was refused (the real path:
/// a webcam that answers after 2.5 s and sends a picture every 2 s; the same
/// words in the Windows job of CI run 44689818084).
#[tokio::test(flavor = "multi_thread")]
async fn a_transcodes_answer_is_never_held_past_what_its_ffmpeg_waits() {
    let (server, publisher) = slow_to_start(Duration::from_millis(2500)).await;
    let (sdp, took) = described(&server, TRANSCODE).await;
    assert!(sdp.contains("m=video") && rate_said(&sdp).is_none(), "{sdp}");
    assert!(took >= Duration::from_millis(3900), "held for the pace while FFmpeg can wait: {took:?}");
    assert!(took < Duration::from_millis(4600), "answered a second before FFmpeg's five are over: {took:?}");
    publisher.abort();

    // A camera that takes longer to answer than the wait allows: at once.
    let (server, publisher) = slow_to_start(Duration::from_millis(4300)).await;
    let (sdp, took) = described(&server, TRANSCODE).await;
    assert!(sdp.contains("m=video"), "{sdp}");
    assert!(took >= Duration::from_millis(4300) && took < Duration::from_millis(4900), "{took:?}");
    publisher.abort();

    // A source that says `#timeout=20`, as openIVR's do, can afford the whole
    // wait after the same slow start.
    let (server, publisher) = slow_to_start(Duration::from_millis(2500)).await;
    let patient = "cam?video&source=ffmpeg:cam%23video%3Dh264%23timeout%3D20&queue=live";
    let (sdp, took) = described(&server, patient).await;
    assert!(sdp.contains("m=video") && rate_said(&sdp).is_none(), "{sdp}");
    assert!(took >= Duration::from_millis(6400) && took < Duration::from_millis(7500), "{took:?}");
    publisher.abort();
}

/// How long that FFmpeg waits is the configuration's when its source says no
/// `#timeout=` (`ffmpeg.timeout`, which the binary hands the server): with
/// 3 s the answer was still held as for five, FFmpeg left after its three and
/// the first viewer of the camera was refused (the real path: a webcam of a
/// picture every 1.2 s, `503` after 3.3 s).
#[tokio::test(flavor = "multi_thread")]
async fn a_transcodes_answer_is_never_held_past_a_timeout_the_configuration_shortened() {
    let three = RtspServerConfig { transcode_timeout: Duration::from_secs(3), ..config() };
    let (server, publisher) = slow_to_start_on(Duration::from_millis(500), three.clone()).await;
    let (sdp, took) = described(&server, TRANSCODE).await;
    assert!(sdp.contains("m=video") && rate_said(&sdp).is_none(), "{sdp}");
    assert!(took >= Duration::from_millis(1900), "held for the pace while FFmpeg can wait: {took:?}");
    assert!(took < Duration::from_millis(2600), "answered a second before FFmpeg's three are over: {took:?}");
    publisher.abort();

    // A source that says its own `#timeout=` is held by that one.
    let (server, publisher) = slow_to_start_on(Duration::from_millis(500), three).await;
    let patient = "cam?video&source=ffmpeg:cam%23video%3Dh264%23timeout%3D20&queue=live";
    let (_, took) = described(&server, patient).await;
    assert!(took >= Duration::from_millis(4400) && took < Duration::from_millis(5500), "{took:?}");
    publisher.abort();
}

/// On the real client: FFmpeg 8 told not to guess (`-fpsprobesize 0`, as the
/// relay's transcodes are) reads the pace the relay says for an H.265 camera,
/// here ten pictures a second from a clip whose own headers say twenty-five.
/// FFmpeg 6.1 and 7.1 do not read the attribute, and keep their guess
/// (`crates/ffmpeg` `version.rs`).
#[tokio::test(flavor = "multi_thread")]
async fn ffmpeg_reads_the_pace_of_a_coded_camera_without_guessing() {
    let (Some(ffmpeg), Some(ffprobe)) = (ffmpeg(), ffprobe()) else { return };
    let clip = Clip { fps: 10, ..Clip::from_annex_b(Codec::H265, &encode(&ffmpeg, Codec::H265, 2).await) };
    let server = camera(clip).await;
    let (sdp, _) = described(&server, TRANSCODE).await;
    assert!(rate_said(&sdp).is_some_and(|r| (r - 10.0).abs() < 0.05), "{sdp}");
    let (_, version, _) = run(&ffprobe, &["-version"], Duration::from_secs(10)).await;
    let release = version.lines().next().and_then(|l| l.strip_prefix("ffprobe version ")).unwrap_or_default();
    let major: Option<u32> =
        release.trim_start_matches('n').chars().take_while(char::is_ascii_digit).collect::<String>().parse().ok();
    if !(release.starts_with("N-") || major.is_some_and(|m| m >= 8)) {
        return;
    }
    let url = server.url(TRANSCODE);
    let args = [
        "-v",
        "error",
        "-rtsp_transport",
        "tcp",
        "-fpsprobesize",
        "0",
        "-show_entries",
        "stream=avg_frame_rate",
        "-of",
        "csv=p=0",
        url.as_str(),
    ];
    let (ok, out, err) = run(&ffprobe, &args, Duration::from_secs(30)).await;
    assert!(ok, "ffprobe failed: {err}");
    let read = out.trim().split_once('/').and_then(|(n, d)| Some(n.parse::<f64>().ok()? / d.parse::<f64>().ok()?));
    assert!(read.is_some_and(|r| (r - 10.0).abs() < 0.05), "FFmpeg read {out:?} where the relay said ten a second");
}

/// The owner's 30-a-second webcam (camera_5) as a connection to it opened on
/// 2026-11-30, the gaps between its pictures as they arrived (ms), then its
/// rate's gaps over and over.
const OPENING_THIRTY: [u64; 16] = [95, 65, 35, 31, 32, 31, 21, 16, 21, 13, 25, 28, 37, 25, 42, 31];
const THEN_THIRTY: [u64; 15] = [40, 32, 32, 29, 37, 39, 10, 55, 33, 30, 39, 33, 24, 43, 32];

/// The first transcode of a Motion JPEG webcam nothing held is told the
/// rate the webcam sends, not the rate its connection opened at: the first
/// three gaps of the owner's 30-a-second webcam read 15.4 a second, and its
/// transcode was told that (`a=framerate:15.437`) and coded 3529 kbit/s with
/// 1800 imposed for as long as it ran (oxrtc's release build on his webcam,
/// 2026-11-30; RC4 of round 2: 3719). Its answer now waits for a second of
/// the webcam's pictures.
#[tokio::test(flavor = "multi_thread")]
async fn the_first_transcode_of_a_webcam_is_told_its_rate_not_its_opening() {
    let factory = Arc::new(Factory::default());
    let mut sinks = factory.handoff("cam", vec![(MediaKind::Video, Codec::Jpeg)]);
    let hub = hub(factory);
    hub.upsert("cam", &["handoff:cam"]).unwrap();
    let server = start(hub, config()).await;
    let publisher = tokio::spawn(async move {
        let sink = sinks.recv().await.unwrap();
        sink.set_tracks(vec![oxrtc_core::TrackInfo::video(Codec::Jpeg)]).unwrap();
        let picture = Bytes::from_static(include_bytes!("data/pil420.jpg"));
        let opened = tokio::time::Instant::now();
        let mut at = 0;
        for gap in OPENING_THIRTY.iter().chain(THEN_THIRTY.iter().cycle()) {
            // Dated as it arrives, as a webcam over HTTP is.
            if sink.publish(Frame::new(0, i64::try_from(at * 90).unwrap(), true, picture.clone())).is_err()
                || at > 20_000
            {
                break;
            }
            at += gap;
            tokio::time::sleep_until(opened + Duration::from_millis(at)).await;
        }
    });
    let (sdp, took) = described(&server, TRANSCODE).await;
    let said = rate_said(&sdp).unwrap_or_else(|| panic!("no rate said to the transcode: {sdp}"));
    assert!((said - 30.0).abs() < 1.5, "{sdp}");
    assert!(took >= Duration::from_millis(900) && took < Duration::from_secs(3), "{took:?}");
    publisher.abort();
}
