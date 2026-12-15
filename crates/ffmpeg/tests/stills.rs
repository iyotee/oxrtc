//! JPEG stills: from an H.265 stream through real FFmpeg (skipped when absent),
//! scaled and turned; a Motion JPEG frame passed through untouched when asked
//! as it is, encoded again when asked another shape, and when its header is
//! one go2rtc's FixJPEG encodes again (served as it came should that fail);
//! by default the latest keyframe, with `Start::NextKeyframe` the first one
//! published after the request.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::path::Path;
use std::time::Duration;

use bytes::Bytes;
use common::{Clip, Harness, encode, ffmpeg, jpeg_size};
use oxrtc_core::Start::{Cached, NextKeyframe};
use oxrtc_core::jpeg::{Rotate, Shape};
use oxrtc_core::{Codec, ConsumerTag, Want};
use oxrtc_ffmpeg::{FfmpegConfig, NEXT_KEYFRAME_WAIT, StillError, Stills};

#[tokio::test(flavor = "multi_thread")]
async fn an_h265_keyframe_becomes_a_jpeg_320_wide() {
    let Some(bin) = ffmpeg() else { return };
    let source = encode(&bin, Codec::H265, "640x360", 2).await;
    let h = Harness::start(
        &bin,
        vec![("cam", Clip::from_annex_b(Codec::H265, &source))],
        &[],
        4,
        Duration::from_secs(20),
        None,
    )
    .await;
    let stream = h.stream("camera", &["clip:cam"]);
    let stills = Stills::new(h.config.clone());
    let jpeg = stills.jpeg(stream.clone(), width(320), Cached).await.unwrap();
    assert_eq!(&jpeg[..2], &[0xff, 0xd8]);
    assert_eq!(&jpeg[jpeg.len() - 2..], &[0xff, 0xd9]);
    assert_eq!(jpeg_size(&jpeg), Some((320, 180)));
    // At its own size, and twice at once.
    let (a, b) = tokio::join!(
        stills.jpeg(stream.clone(), Shape::default(), Cached),
        stills.jpeg(stream.clone(), Shape::default(), Cached)
    );
    assert_eq!(jpeg_size(&a.unwrap()), Some((640, 360)));
    assert_eq!(jpeg_size(&b.unwrap()), Some((640, 360)));
    // go2rtc's `height`, `width` and `height`, and `rotate`: scaled, then turned.
    let cases = [
        (Shape { height: Some(90), ..Shape::default() }, (160, 90)),
        (Shape { width: Some(320), height: Some(100), rotate: Rotate::None }, (320, 100)),
        (Shape { width: Some(320), rotate: Rotate::Quarter, ..Shape::default() }, (180, 320)),
        (Shape { rotate: Rotate::Half, ..Shape::default() }, (640, 360)),
        (Shape { rotate: Rotate::ThreeQuarters, ..Shape::default() }, (360, 640)),
    ];
    for (shape, size) in cases {
        assert_eq!(jpeg_size(&stills.jpeg(stream.clone(), shape, Cached).await.unwrap()), Some(size), "{shape:?}");
    }
}

fn width(w: u32) -> Shape {
    Shape { width: Some(w), ..Shape::default() }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_jpeg_frame_asked_another_shape_is_encoded_again() {
    let Some(bin) = ffmpeg() else { return };
    let dir = std::env::temp_dir().join(format!("oxrtc-still-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("picture.jpg");
    let made = std::process::Command::new(&bin)
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc=size=640x360", "-frames:v", "1"])
        .arg(&file)
        .status()
        .unwrap();
    assert!(made.success());
    let picture = Bytes::from(std::fs::read(&file).unwrap());
    let _ = std::fs::remove_dir_all(&dir);
    let h =
        Harness::start(&bin, vec![("webcam", Clip::jpeg(picture.clone()))], &[], 4, Duration::from_secs(5), None).await;
    let stream = h.stream("webcam", &["clip:webcam"]);
    let stills = Stills::new(h.config.clone());
    assert_eq!(stills.jpeg(stream.clone(), Shape::default(), Cached).await.unwrap(), picture, "as it is");
    let turned = Shape { width: Some(320), rotate: Rotate::Quarter, ..Shape::default() };
    assert_eq!(jpeg_size(&stills.jpeg(stream, turned, Cached).await.unwrap()), Some((180, 320)));
}

/// A picture FFmpeg writes (JFIF first), made in a directory of its own.
fn jfif_picture(bin: &Path, name: &str) -> Bytes {
    let dir = std::env::temp_dir().join(format!("oxrtc-still-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("picture.jpg");
    let made = std::process::Command::new(bin)
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc=size=640x360", "-frames:v", "1"])
        .arg(&file)
        .status()
        .unwrap();
    assert!(made.success());
    let picture = Bytes::from(std::fs::read(&file).unwrap());
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(&picture[6..10], b"JFIF");
    picture
}

/// `picture` with a comment segment in front of its JFIF one, as an
/// mjpg-streamer camera writes its pictures: what go2rtc's FixJPEG encodes again.
fn comment_first(picture: &[u8]) -> Bytes {
    let mut out = vec![0xff, 0xd8, 0xff, 0xfe, 0, 8, b'c', b'a', b'm', b'e', b'r', b'a'];
    out.extend_from_slice(&picture[2..]);
    Bytes::from(out)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_jpeg_frame_whose_header_file_tools_cannot_read_is_encoded_again() {
    let Some(bin) = ffmpeg() else { return };
    let picture = comment_first(&jfif_picture(&bin, "comment"));
    let h =
        Harness::start(&bin, vec![("webcam", Clip::jpeg(picture.clone()))], &[], 4, Duration::from_secs(5), None).await;
    let stream = h.stream("webcam", &["clip:webcam"]);
    let stills = Stills::new(h.config.clone());
    let still = stills.jpeg(stream, Shape::default(), Cached).await.unwrap();
    assert_ne!(still, picture, "encoded again, as go2rtc's FixJPEG does");
    assert_eq!(&still[6..10], b"JFIF", "a header Python's imghdr and Telegram read");
    assert_eq!(jpeg_size(&still), Some((640, 360)), "at its own size");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_jpeg_frame_that_cannot_be_encoded_again_is_served_as_it_came() {
    let picture = comment_first(&[0xff, 0xd8, 0xff, 0xe0, 0, 2, 0xff, 0xd9]);
    let missing = Path::new("no-such-ffmpeg-binary");
    let h = Harness::start(missing, vec![("mjpeg", Clip::jpeg(picture.clone()))], &[], 4, Duration::from_secs(5), None)
        .await;
    let stream = h.stream("webcam", &["clip:mjpeg"]);
    let stills = Stills::new(FfmpegConfig { bin: missing.to_owned(), ..FfmpegConfig::default() });
    assert_eq!(
        stills.jpeg(stream, Shape::default(), Cached).await.unwrap(),
        picture,
        "as go2rtc: the picture, not an error"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_jpeg_frame_is_returned_as_it_is() {
    let frame = Bytes::from_static(&[0xff, 0xd8, 0xff, 0xe0, 0, 2, 0xff, 0xd9]);
    let missing = Path::new("no-such-ffmpeg-binary");
    let h =
        Harness::start(missing, vec![("mjpeg", Clip::jpeg(frame.clone()))], &[], 4, Duration::from_secs(5), None).await;
    let stream = h.stream("webcam", &["clip:mjpeg"]);
    let stills = Stills::new(FfmpegConfig { bin: missing.to_owned(), ..FfmpegConfig::default() });
    assert_eq!(stills.jpeg(stream, Shape::default(), Cached).await.unwrap(), frame);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_ffmpeg_and_bad_widths_are_errors() {
    let source = Bytes::from_static(&[0, 0, 0, 2, 0x65, 0x88]);
    let missing = Path::new("no-such-ffmpeg-binary");
    let mut clip = Clip::jpeg(source);
    clip.track = oxrtc_core::TrackInfo::video(Codec::H264);
    let h = Harness::start(missing, vec![("cam", clip)], &[], 4, Duration::from_secs(5), None).await;
    let stream = h.stream("camera", &["clip:cam"]);
    let stills = Stills::new(FfmpegConfig { bin: missing.to_owned(), ..FfmpegConfig::default() });
    assert!(matches!(stills.jpeg(stream.clone(), Shape::default(), Cached).await, Err(StillError::Spawn(_))));
    assert_eq!(stills.jpeg(stream.clone(), width(0), Cached).await, Err(StillError::Width));
    assert_eq!(stills.jpeg(stream.clone(), width(100_000), Cached).await, Err(StillError::Width));
    let high = Shape { height: Some(7681), ..Shape::default() };
    assert_eq!(stills.jpeg(stream, high, Cached).await, Err(StillError::Width));
}

/// A Motion JPEG camera whose pictures say their number (an `APP0` segment
/// of the number, served as it came), a keyframe every 10 pictures 20 ms
/// apart: a group of 200 ms.
fn numbered_camera() -> Clip {
    let frames =
        (0..100u8).map(|n| (n % 10 == 0, Bytes::from(vec![0xff, 0xd8, 0xff, 0xe0, 0, 3, n, 0xff, 0xd9]))).collect();
    Clip { frames, interval: Duration::from_millis(20), ..Clip::jpeg(Bytes::new()) }
}

/// Pictures the camera published so far.
fn published(stream: &oxrtc_core::Stream) -> u64 {
    stream.snapshot().sources[0].frames
}

#[tokio::test(flavor = "multi_thread")]
async fn the_next_keyframe_is_a_picture_published_after_the_request() {
    let missing = Path::new("no-such-ffmpeg-binary");
    let h = Harness::start(missing, vec![("numbered", numbered_camera())], &[], 4, Duration::from_secs(5), None).await;
    let stream = h.stream("webcam", &["clip:numbered"]);
    let stills = Stills::new(FfmpegConfig { bin: missing.to_owned(), ..FfmpegConfig::default() });
    // The camera runs, held by a reader of the test's own, and its group is
    // a few pictures past its keyframe: the cached keyframe is older than
    // the request.
    let _keeper = stream.subscribe(&Want::all(), ConsumerTag::new("keep")).await.unwrap();
    let ready = |s: &oxrtc_core::Stream| published(s) > 20 && (3..=6).contains(&(published(s) % 10));
    for picked in [Cached, NextKeyframe] {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while !ready(&stream) {
            assert!(tokio::time::Instant::now() < deadline, "the camera did not run");
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        let asked = published(&stream);
        let still = stills.jpeg(stream.clone(), Shape::default(), picked).await.unwrap();
        let number = u64::from(still[6]);
        assert_eq!(number % 10, 0, "{picked:?}: a keyframe");
        // The numbers wrap at 100; the camera has published far fewer since.
        let latest_keyframe = (asked - 1) / 10 * 10 % 100;
        match picked {
            Cached => assert_eq!(number, latest_keyframe, "the cached keyframe, asked at {asked}"),
            NextKeyframe => assert_eq!(number, (latest_keyframe + 10) % 100, "the next one, asked at {asked}"),
        }
    }
}

/// A camera whose next keyframe is far off (one keyframe in a 40 s loop):
/// `start=next` gives up after [`NEXT_KEYFRAME_WAIT`] with an error naming
/// it, where the default answers the cached keyframe at once.
#[tokio::test(start_paused = true)]
async fn the_next_keyframe_is_waited_for_at_most_its_bound() {
    let missing = Path::new("no-such-ffmpeg-binary");
    let picture = |n: u32| Bytes::from(vec![0xff, 0xd8, 0xff, 0xe0, 0, 3, u8::try_from(n % 200).unwrap(), 0xff, 0xd9]);
    let frames = (0..2000u32).map(|n| (n == 0, picture(n))).collect();
    let sparse = Clip { frames, interval: Duration::from_millis(20), ..Clip::jpeg(Bytes::new()) };
    let h = Harness::start(missing, vec![("sparse", sparse)], &[], 4, Duration::from_secs(5), None).await;
    let stream = h.stream("webcam", &["clip:sparse"]);
    let stills = Stills::new(FfmpegConfig { bin: missing.to_owned(), ..FfmpegConfig::default() });
    let _keeper = stream.subscribe(&Want::all(), ConsumerTag::new("keep")).await.unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while published(&stream) < 5 {
        assert!(tokio::time::Instant::now() < deadline, "the camera did not run");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let asked = tokio::time::Instant::now();
    let next = stills.jpeg(stream.clone(), Shape::default(), NextKeyframe).await;
    assert_eq!(next, Err(StillError::NoKeyframe(NEXT_KEYFRAME_WAIT)));
    let waited = asked.elapsed();
    assert!(waited >= NEXT_KEYFRAME_WAIT && waited < NEXT_KEYFRAME_WAIT + Duration::from_secs(1), "{waited:?}");
    let cached = stills.jpeg(stream, Shape::default(), Cached).await.unwrap();
    assert_eq!(cached[6], 0, "the cached keyframe, the camera's one");
}

/// A source whose first keyframe is 15 s away (a transcode still probing a
/// slow camera): the default still waits for it, as go2rtc 1.9.15 does,
/// where it answered `500` after 10 s.
#[tokio::test(start_paused = true)]
async fn the_first_keyframe_of_a_source_still_starting_is_waited_for() {
    let missing = Path::new("no-such-ffmpeg-binary");
    let picture = Bytes::from_static(&[0xff, 0xd8, 0xff, 0xe0, 0, 3, 7, 0xff, 0xd9]);
    let frames = (0..400u32).map(|n| (n == 150, picture.clone())).collect();
    let late = Clip { frames, interval: Duration::from_millis(100), ..Clip::jpeg(Bytes::new()) };
    let h = Harness::start(missing, vec![("late", late)], &[], 4, Duration::from_secs(60), None).await;
    let stream = h.stream("webcam", &["clip:late"]);
    let stills = Stills::new(FfmpegConfig { bin: missing.to_owned(), ..FfmpegConfig::default() });
    let asked = tokio::time::Instant::now();
    let still = stills.jpeg(stream, Shape::default(), Cached).await.unwrap();
    assert_eq!(still, picture);
    assert!(asked.elapsed() >= Duration::from_secs(14), "{:?}", asked.elapsed());
}
