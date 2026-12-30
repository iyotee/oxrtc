//! The Motion JPEG reader on what FFmpeg 8 really writes: the pictures of
//! `-f mjpeg` and of `-f mpjpeg` are byte for byte the ones FFmpeg writes one
//! per file, junk in front and a picture cut short lose exactly that picture,
//! and a pump on a TCP socket FFmpeg serves tells the format by itself.
//! Skipped when FFmpeg is absent (a failure where OXRTC_NO_SKIP is set).
#![allow(dead_code, missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

#[path = "../../rtsp-server/tests/common/tools.rs"]
mod tools;

mod common;

use std::path::{Path, PathBuf};
use std::time::Duration;

use oxrtc_core::SourceError;
use oxrtc_rawfmt::{Format, ReaderOptions, Registry, Unit};
use tools::{ffmpeg, run};

/// Two seconds of pictures that all differ, at 25 a second.
const PICTURES: usize = 50;

async fn ff(ffmpeg: &Path, args: &[&str]) {
    let mut all = vec!["-hide_banner", "-loglevel", "error", "-y"];
    all.extend_from_slice(args);
    let (ok, _, err) = run(ffmpeg, &all, Duration::from_secs(300)).await;
    assert!(ok, "ffmpeg {args:?}: {err}");
}

/// The stream of pictures, and each of its packets as FFmpeg writes it alone.
async fn made(ffmpeg: &Path, dir: &Path) -> (PathBuf, Vec<Vec<u8>>) {
    let file = dir.join("all.mjpeg");
    let target = file.to_str().unwrap();
    let input = "testsrc2=size=640x360:rate=25:duration=2";
    ff(ffmpeg, &["-f", "lavfi", "-i", input, "-c:v", "mjpeg", "-q:v", "4", "-f", "mjpeg", target]).await;
    let each = dir.join("%03d.jpg");
    ff(ffmpeg, &["-f", "mjpeg", "-i", target, "-c", "copy", "-f", "image2", each.to_str().unwrap()]).await;
    let pictures: Vec<Vec<u8>> =
        (1..=PICTURES).map(|n| std::fs::read(dir.join(format!("{n:03}.jpg"))).unwrap()).collect();
    assert_eq!(std::fs::read(&file).unwrap(), pictures.concat(), "FFmpeg's stream is its pictures end to end");
    (file, pictures)
}

async fn as_parts(ffmpeg: &Path, file: &Path) -> Vec<u8> {
    let parts = file.with_extension("mpjpeg");
    let input = file.to_str().unwrap();
    let args = ["-f", "mjpeg", "-i", input, "-c", "copy", "-boundary_tag", "oxrtctag", "-f", "mpjpeg"];
    let mut all = args.to_vec();
    all.push(parts.to_str().unwrap());
    ff(ffmpeg, &all).await;
    std::fs::read(parts).unwrap()
}

fn read(format: Format, bytes: &[u8], step: usize) -> Vec<Vec<u8>> {
    let mut reader = Registry::builtin().build(&format, &ReaderOptions::default()).unwrap();
    let mut out = Vec::new();
    for piece in bytes.chunks(step) {
        reader.push(piece, &mut out).unwrap();
    }
    reader.finish(&mut out);
    out.into_iter().filter_map(|u| if let Unit::Frame(f) = u { Some(f.data.to_vec()) } else { None }).collect()
}

fn same(got: &[Vec<u8>], want: &[Vec<u8>], what: &str) {
    assert_eq!(got.len(), want.len(), "{what}: pictures");
    for (n, (g, w)) in got.iter().zip(want).enumerate() {
        assert!(g == w, "{what}: picture {n} is {} bytes, FFmpeg's {}", g.len(), w.len());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_pictures_of_both_framings_are_ffmpegs_own_bytes() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let dir = tempfile::tempdir().unwrap();
    let (file, pictures) = made(&ffmpeg, dir.path()).await;
    let raw = std::fs::read(&file).unwrap();
    let parts = as_parts(&ffmpeg, &file).await;
    for step in [1, 1000, 65_536] {
        same(&read(Format::Mjpeg, &raw, step), &pictures, "mjpeg");
        same(&read(Format::MultipartJpeg, &parts, step), &pictures, "mpjpeg");
    }

    // 1 KiB of junk in front, the tenth picture without its last 100 bytes.
    let mut cut = pictures.clone();
    let tenth = cut.remove(9);
    let mut broken = vec![0x5a; 1024];
    for (n, picture) in pictures.iter().enumerate() {
        let keep = if n == 9 { tenth.len() - 100 } else { picture.len() };
        broken.extend_from_slice(&picture[..keep]);
    }
    same(&read(Format::Mjpeg, &broken, 4096), &cut, "a broken stream");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pump_on_a_socket_ffmpeg_serves_tells_each_framing_and_publishes_every_picture() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let dir = tempfile::tempdir().unwrap();
    let (file, pictures) = made(&ffmpeg, dir.path()).await;
    let input = file.to_str().unwrap();
    for muxer in ["mjpeg", "mpjpeg"] {
        // `-re`: FFmpeg sends the file at its own pace, as a camera would.
        let args = ["-re", "-f", "mjpeg", "-i", input, "-c", "copy", "-f", muxer];
        let served = common::served(&ffmpeg, &args, None).await;
        assert_eq!(served.result, Err(SourceError::Ended), "{muxer}");
        assert_eq!(served.published, PICTURES as u64, "{muxer}");
        // A subscriber that attaches after the track is announced may miss the
        // first ones, never one after.
        let got: Vec<Vec<u8>> = served.frames.iter().map(|(_, data)| data.to_vec()).collect();
        assert!(got.len() > PICTURES / 2, "{muxer}: {} pictures", got.len());
        same(&got, &pictures[PICTURES - got.len()..], muxer);
        assert!(served.frames.windows(2).all(|w| w[1].0 > w[0].0), "{muxer}: times go forward");
        // Dated by the pace of arrival: two seconds of pictures, give or take.
        let span = served.frames.last().unwrap().0 - served.frames[0].0;
        let want = 3600 * (got.len() as i64 - 1);
        assert!((span - want).abs() < 90_000, "{muxer}: {span} ticks for {} pictures", got.len());
        eprintln!("{muxer}: {} pictures, first after {:?}, {span} ticks", got.len(), served.first);
    }
}
