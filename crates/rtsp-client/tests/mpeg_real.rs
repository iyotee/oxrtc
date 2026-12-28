//! The MPEG depacketizers (F30 MPG3) on the real path: FFmpeg 8.0.1 makes a short
//! clip of each codec and serves it over RTSP (as a camera, `-rtsp_flags
//! publish`) to go2rtc 1.9.15 and to MediaMTX 1.21.3 (FFmpeg's own `-rtsp_flags
//! listen` serves nobody on this machine). The
//! client reads it from the server, the frames it gets are written to a file as they are, and
//! FFmpeg decodes that file and the clip itself: the checksum of every decoded
//! frame (picture) must be the same, in the same order. For sound the file read must be,
//! byte for byte, a run of the clip's own frames (a decoder that joins in the middle does not
//! reproduce the decode of the whole clip), and FFmpeg decodes it.
//!
//! The go2rtc route skips itself when a program is missing and
//! fail where `OXRTC_NO_SKIP` is set (`OXRTC_FFMPEG`, `OXRTC_GO2RTC`); the
//! MediaMTX one is `#[ignore]`d, as CI has none (`OXRTC_MEDIAMTX`).
// Test code: a failed expectation is a panic by design.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use common::real::{DEFAULT_FFMPEG, DEFAULT_MEDIAMTX, Scratch, program, spawn};
use oxrtc_core::{Codec, ConsumerTag, Event, MediaKind, Want};

/// One codec: how FFmpeg makes the clip, and what the file of it is.
struct Clip {
    name: &'static str,
    /// The input and encoder options, before the output.
    make: &'static [&'static str],
    /// FFmpeg's name for the elementary stream file.
    format: &'static str,
    codec: Codec,
}

const CLIPS: [Clip; 4] = [
    Clip {
        name: "mpeg4",
        make: &[
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=352x288:rate=25",
            "-t",
            "5",
            "-c:v",
            "mpeg4",
            "-g",
            "25",
            "-bf",
            "2",
            "-qscale:v",
            "3",
        ],
        format: "m4v",
        codec: Codec::Mpeg4Video,
    },
    Clip {
        name: "mpeg2",
        make: &[
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=352x288:rate=25",
            "-t",
            "5",
            "-c:v",
            "mpeg2video",
            "-g",
            "12",
            "-bf",
            "2",
            "-b:v",
            "1M",
        ],
        format: "mpeg2video",
        codec: Codec::Mpeg12Video,
    },
    Clip {
        name: "mp2",
        make: &["-f", "lavfi", "-i", "sine=frequency=440:sample_rate=44100", "-t", "5", "-c:a", "mp2", "-b:a", "128k"],
        format: "mp2",
        codec: Codec::MpegAudio,
    },
    Clip {
        name: "mp3",
        make: &[
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=660:sample_rate=48000",
            "-t",
            "5",
            "-c:a",
            "libmp3lame",
            "-b:a",
            "128k",
        ],
        format: "mp3",
        codec: Codec::MpegAudio,
    },
];

fn args(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

async fn run(ffmpeg: &Path, list: &[String], dir: &Path) -> std::process::ExitStatus {
    tokio::process::Command::new(ffmpeg)
        .args(list)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await
        .unwrap()
}

/// Makes the clip file.
async fn make_clip(ffmpeg: &Path, clip: &Clip, dir: &Path) {
    let file = format!("clip.{}", clip.format);
    let mut make = args(&["-v", "error", "-y"]);
    make.extend(clip.make.iter().map(|s| (*s).to_owned()));
    make.extend(args(&["-f", clip.format, &file]));
    assert!(run(ffmpeg, &make, dir).await.success(), "{}: FFmpeg could not make the clip", clip.name);
}

/// FFmpeg publishing the clip, as it is, at the pace of its own clock, to `target`.
fn publish(ffmpeg: &Path, clip: &Clip, dir: &Path, target: &str) -> tokio::process::Child {
    let file = format!("clip.{}", clip.format);
    let list = args(&["-v", "error", "-re", "-i", &file, "-c", "copy", "-f", "rtsp", "-rtsp_transport", "tcp", target]);
    spawn(ffmpeg, &list, dir, "publisher.log")
}

/// The checksum of every frame FFmpeg decodes from `file`, one line each.
async fn decoded(ffmpeg: &Path, file: &str, format: &str, dir: &Path) -> Vec<String> {
    let out = format!("{file}.md5");
    let audio = matches!(format, "mp2" | "mp3");
    // The muxer's name is not always the demuxer's: FFmpeg reads raw MPEG-1/2 video as
    // `mpegvideo` and raw MP2 as `mp3`, and refuses `-f mpeg2video` or `-f mp2` on an input.
    let demuxer = match format {
        "mpeg2video" => "mpegvideo",
        "mp2" => "mp3",
        other => other,
    };
    let mut list = args(&["-v", "error", "-y", "-f", demuxer, "-i", file]);
    if audio {
        list.extend(args(&["-c:a", "pcm_s16le"]));
    }
    list.extend(args(&["-f", "framemd5", &out]));
    assert!(run(ffmpeg, &list, dir).await.success(), "FFmpeg could not decode {file}");
    std::fs::read_to_string(dir.join(&out))
        .unwrap()
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| l.rsplit(',').next().unwrap().trim().to_owned())
        .collect()
}

/// Reads the stream at `url` until it has gone quiet after at least `least` frames, and writes the frames out.
async fn read_into(url: &str, clip: &Clip, least: usize, dir: &Path) -> usize {
    let hub = common::hub(vec![]);
    let stream = hub.upsert("cam", &[url.to_owned()]).unwrap();
    let kind = if clip.codec.kind() == MediaKind::Video { "video" } else { "audio" };
    let mut sub = tokio::time::timeout(
        Duration::from_secs(40),
        stream.subscribe(&Want::from_query(kind).unwrap(), ConsumerTag::new("mpeg-real")),
    )
    .await
    .expect("subscribe timed out")
    .unwrap_or_else(|e| panic!("{}: subscribe failed: {e:?}, source {:?}", clip.name, stream.snapshot().sources));
    let mut bytes = Vec::new();
    let (mut frames, mut keyframes) = (0usize, 0usize);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(40);
    loop {
        let quiet = if frames >= least { Duration::from_secs(3) } else { Duration::from_secs(20) };
        match tokio::time::timeout(quiet.min(deadline - tokio::time::Instant::now()), sub.recv()).await {
            Ok(Ok(Event::Tracks(tracks))) => {
                assert_eq!(tracks.len(), 1, "{}: {tracks:?}", clip.name);
                assert_eq!(tracks[0].codec, clip.codec, "{}: {tracks:?}", clip.name);
            }
            Ok(Ok(Event::Frame { frame, .. })) => {
                frames += 1;
                keyframes += usize::from(frame.keyframe);
                bytes.extend_from_slice(&frame.data);
            }
            Ok(Ok(Event::Discontinuity)) => {}
            _ => break,
        }
    }
    assert!(frames >= least, "{}: {frames} frames", clip.name);
    assert!(keyframes >= 1, "{}: no keyframe", clip.name);
    std::fs::write(dir.join(format!("read.{}", clip.format)), bytes).unwrap();
    frames
}

/// Prints the tail of the helper programs' logs when a test fails.
struct Logs(PathBuf);

impl Drop for Logs {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            return;
        }
        if let Ok(keep) = std::env::var("OXRTC_KEEP_DIR") {
            // For a look at the clip and what was read: copy the folder before the scratch goes.
            let _ = std::fs::create_dir_all(&keep);
            for entry in std::fs::read_dir(&self.0).into_iter().flatten().flatten() {
                let _ = std::fs::copy(entry.path(), std::path::Path::new(&keep).join(entry.file_name()));
            }
        }
        for log in ["publisher.log", "go2rtc.log", "mediamtx.log"] {
            if let Ok(text) = std::fs::read_to_string(self.0.join(log)) {
                let tail: Vec<&str> = text.lines().rev().take(12).collect();
                eprintln!("--- {log}\n{}", tail.into_iter().rev().collect::<Vec<_>>().join("\n"));
            }
        }
    }
}

/// A server and where to read from it and publish to it; the box keeps it alive.
type Front = (String, String, Box<dyn std::any::Any>);

/// One clip through the server `front` starts in `dir`.
async fn check(clip: &Clip, route: &str, front: impl AsyncFnOnce(&Path) -> Front) {
    let Some(ffmpeg) = program("OXRTC_FFMPEG", DEFAULT_FFMPEG) else { return };
    let scratch = Scratch::new(&format!("{}-{route}", clip.name));
    let dir: PathBuf = scratch.0.clone();
    let _logs = Logs(dir.clone());
    make_clip(&ffmpeg, clip, &dir).await;
    let (read, write, keep) = front(&dir).await;
    let publisher = publish(&ffmpeg, clip, &dir, &write);
    let least = if clip.codec.kind() == MediaKind::Video { 60 } else { 100 };
    read_into(&format!("{read}#timeout=30"), clip, least, &dir).await;
    drop((publisher, keep));
    let want = decoded(&ffmpeg, &format!("clip.{}", clip.format), clip.format, &dir).await;
    let got = decoded(&ffmpeg, &format!("read.{}", clip.format), clip.format, &dir).await;
    if clip.codec.kind() == MediaKind::Audio {
        // A decoder that joins a stream in the middle does not reproduce the decode of the whole
        // clip (MP3's bit reservoir, MP2's noise-shaped rounding carry state forward), so the
        // proof for sound is stronger: what was read is, byte for byte, a run of the clip's own
        // frames, and FFmpeg decodes it.
        let (clip_bytes, read_bytes) = (
            std::fs::read(dir.join(format!("clip.{}", clip.format))).unwrap(),
            std::fs::read(dir.join(format!("read.{}", clip.format))).unwrap(),
        );
        let probe = &read_bytes[..read_bytes.len().min(64)];
        let at = clip_bytes
            .windows(probe.len())
            .position(|w| w == probe)
            .unwrap_or_else(|| panic!("{} over {route}: what was read begins nowhere in the clip", clip.name));
        let run = read_bytes.len().min(clip_bytes.len() - at);
        assert_eq!(read_bytes[..run], clip_bytes[at..at + run], "{} over {route}: the frames read differ", clip.name);
        assert!(got.len() >= least / 2, "{} over {route}: FFmpeg decodes {} frames", clip.name, got.len());
        return;
    }
    assert!(
        got.len() >= least.min(want.len()) / 2,
        "{} over {route}: FFmpeg decodes {} of {} frames",
        clip.name,
        got.len(),
        want.len()
    );
    // The reader may join a moment after the publisher started: it begins at
    // the first picture it got, so the frames line up from where it begins.
    let start = want.iter().position(|frame| Some(frame) == got.first());
    let Some(start) = start else {
        panic!("{} over {route}: the first decoded frame is not any of the clip's {} frames", clip.name, want.len());
    };
    let same = got.iter().zip(&want[start..]).take_while(|(a, b)| a == b).count();
    assert_eq!(
        same,
        got.len().min(want.len() - start),
        "{} over {route}: decoded frame {same} (clip frame {}) differs (of {} and {})",
        clip.name,
        start + same,
        got.len(),
        want.len()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mpeg_clips_through_go2rtc_decode_the_same() {
    let Some(go2rtc) = program("OXRTC_GO2RTC", "K:/LABS/CascadeProjects/bench-bin/go2rtc-1.9.15/go2rtc.exe") else {
        return;
    };
    for clip in &CLIPS {
        // go2rtc 1.9.15 takes only the MPEG-4 publisher of the four: for MPEG-1/2 video and
        // MPEG audio its stream stays without a producer (MediaMTX carries them, below).
        if clip.name != "mpeg4" {
            continue;
        }
        let go2rtc = go2rtc.clone();
        check(clip, "go2rtc", async move |dir| {
            let [api, rtsp, webrtc, srtp] = [(); 4].map(|()| common::free_port());
            let config = format!(
                "api:\n  listen: \"127.0.0.1:{api}\"\nrtsp:\n  listen: \"127.0.0.1:{rtsp}\"\n\
                 webrtc:\n  listen: \"127.0.0.1:{webrtc}\"\nsrtp:\n  listen: \"127.0.0.1:{srtp}\"\n\
                 streams:\n  cam: \"\"\n"
            );
            std::fs::write(dir.join("go2rtc.yaml"), config).unwrap();
            let child = spawn(&go2rtc, &args(&["-config", "go2rtc.yaml"]), dir, "go2rtc.log");
            wait_listening(rtsp).await;
            let url = format!("rtsp://127.0.0.1:{rtsp}/cam");
            (url.clone(), url, Box::new(child) as Box<dyn std::any::Any>)
        })
        .await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs OXRTC_MEDIAMTX"]
async fn mpeg_clips_through_mediamtx_decode_the_same() {
    let Some(mediamtx) = program("OXRTC_MEDIAMTX", DEFAULT_MEDIAMTX) else { return };
    for clip in &CLIPS {
        // All four, MPEG-2 video and MPEG audio included (the first attempt read the muxer's names as
        // demuxer names and so could not decode even FFmpeg's own clip).
        let mediamtx = mediamtx.clone();
        check(clip, "mediamtx", async move |dir| {
            let rtsp = common::free_port();
            let off = ["api", "metrics", "pprof", "playback", "rtmp", "hls", "webrtc", "srt", "moq"]
                .map(|protocol| format!("{protocol}: no\n"))
                .concat();
            let config = format!("{off}rtspTransports: [tcp]\nrtspAddress: 127.0.0.1:{rtsp}\npaths:\n  cam:\n");
            std::fs::write(dir.join("mediamtx.yml"), config).unwrap();
            let child = spawn(&mediamtx, &args(&["mediamtx.yml"]), dir, "mediamtx.log");
            wait_listening(rtsp).await;
            let url = format!("rtsp://127.0.0.1:{rtsp}/cam");
            (url.clone(), url, Box::new(child) as Box<dyn std::any::Any>)
        })
        .await;
    }
}

async fn wait_listening(port: u16) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    while tokio::net::TcpStream::connect(("127.0.0.1", port)).await.is_err() {
        assert!(tokio::time::Instant::now() < deadline, "nothing listens on {port}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}
