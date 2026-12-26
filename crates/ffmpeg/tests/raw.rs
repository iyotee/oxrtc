//! `stream.y4m`'s raw video (P7): real FFmpeg (skipped when absent) fed a
//! camera's pictures writes YUV4MPEG2, scaled and turned as asked; the
//! readers are bounded and a reader that goes frees its process.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::time::Duration;

use bytes::{Bytes, BytesMut};
use common::{Clip, Harness, encode, ffmpeg};
use oxrtc_core::jpeg::{Rotate, Shape};
use oxrtc_core::{Codec, ConsumerTag};
use oxrtc_ffmpeg::{MAX_READERS, RawError, RawStream, RawVideo};

/// The file's header line and `frames` frames of it.
async fn read(file: &mut RawStream, frames: usize) -> (String, usize, Vec<Bytes>) {
    let mut data = BytesMut::new();
    let mut header = None;
    let mut size = 0;
    let mut got = Vec::new();
    while got.len() < frames {
        let chunk = tokio::time::timeout(Duration::from_secs(20), file.next()).await.expect("a chunk in time");
        data.extend_from_slice(&chunk.expect("the file goes on"));
        if header.is_none()
            && let Some(end) = data.iter().position(|b| *b == b'\n')
        {
            let line = String::from_utf8(data.split_to(end + 1).to_vec()).unwrap();
            let word = |key: char| line.split(' ').find_map(|w| w.strip_prefix(key)).unwrap().to_owned();
            let (w, h): (usize, usize) = (word('W').parse().unwrap(), word('H').parse().unwrap());
            // 4:2:0, which a yuv420p picture is written as.
            assert!(word('C').starts_with("420"), "{line}");
            size = w * h * 3 / 2;
            header = Some(line);
        }
        while header.is_some() && data.len() >= 6 + size {
            assert_eq!(&data[..6], b"FRAME\n");
            let _ = data.split_to(6);
            got.push(data.split_to(size).freeze());
        }
    }
    (header.unwrap(), size, got)
}

fn shape(width: Option<u32>, height: Option<u32>, rotate: Rotate) -> Shape {
    Shape { width, height, rotate }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_h264_camera_is_written_as_yuv4mpeg2_scaled_and_turned() {
    let Some(bin) = ffmpeg() else { return };
    let source = encode(&bin, Codec::H264, "640x360", 2).await;
    let h = Harness::start(
        &bin,
        vec![("cam", Clip::from_annex_b(Codec::H264, &source))],
        &[],
        8,
        Duration::from_secs(20),
        None,
    )
    .await;
    let stream = h.stream("camera", &["clip:cam"]);
    let raw = RawVideo::new(h.config.clone());
    for (asked, (w, h)) in [
        (Shape::default(), (640, 360)),
        (shape(Some(320), None, Rotate::None), (320, 180)),
        (shape(None, Some(90), Rotate::None), (160, 90)),
        (shape(None, None, Rotate::Quarter), (360, 640)),
        (shape(Some(320), Some(100), Rotate::None), (320, 100)),
    ] {
        let mut file = raw.y4m(stream.clone(), asked, ConsumerTag::new("yuv4mpegpipe")).await.unwrap();
        let (header, size, frames) = read(&mut file, 3).await;
        assert!(header.starts_with(&format!("YUV4MPEG2 W{w} H{h} ")), "{asked:?}: {header}");
        assert_eq!(size, w * h * 3 / 2);
        // A picture that is not black: the test pattern, not an empty buffer.
        assert!(frames.iter().all(|f| f.iter().any(|b| *b > 40)), "{asked:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_readers_are_bounded_and_one_that_goes_frees_its_process() {
    let Some(bin) = ffmpeg() else { return };
    let source = encode(&bin, Codec::H264, "160x90", 2).await;
    let h = Harness::start(
        &bin,
        vec![("cam", Clip::from_annex_b(Codec::H264, &source))],
        &[],
        16,
        Duration::from_secs(20),
        None,
    )
    .await;
    let stream = h.stream("camera", &["clip:cam"]);
    let raw = RawVideo::new(h.config.clone());
    let mut held = Vec::new();
    for _ in 0..MAX_READERS {
        held.push(raw.y4m(stream.clone(), Shape::default(), ConsumerTag::new("yuv4mpegpipe")).await.unwrap());
    }
    let refused = raw.y4m(stream.clone(), Shape::default(), ConsumerTag::new("yuv4mpegpipe")).await.err();
    assert_eq!(refused, Some(RawError::Busy(MAX_READERS)));
    // One goes: its process ends and its place is free.
    drop(held.pop());
    let mut again = None;
    for _ in 0..100 {
        match raw.y4m(stream.clone(), Shape::default(), ConsumerTag::new("yuv4mpegpipe")).await {
            Ok(file) => {
                again = Some(file);
                break;
            }
            Err(RawError::Busy(_)) => tokio::time::sleep(Duration::from_millis(100)).await,
            Err(other) => panic!("{other}"),
        }
    }
    assert!(again.is_some(), "the place of a reader that went is free again");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stream_with_no_picture_or_a_side_out_of_range_is_refused() {
    let Some(bin) = ffmpeg() else { return };
    let h = Harness::start(&bin, vec![("tone", Clip::pcma())], &[], 4, Duration::from_secs(5), None).await;
    let stream = h.stream("tone", &["clip:tone"]);
    let raw = RawVideo::new(h.config.clone());
    let error = raw.y4m(stream.clone(), Shape::default(), ConsumerTag::new("yuv4mpegpipe")).await.err().unwrap();
    assert!(matches!(error, RawError::Subscribe(_)), "{error}");
    for side in [0, oxrtc_ffmpeg::MAX_WIDTH + 1] {
        let asked = shape(Some(side), None, Rotate::None);
        assert_eq!(raw.y4m(stream.clone(), asked, ConsumerTag::new("yuv4mpegpipe")).await.err(), Some(RawError::Width));
    }
}
