//! `udp://` against the real thing: FFmpeg 8 writing MPEG-TS to a UDP port a
//! listening source holds, read through the hub as a consumer would. The
//! layouts of an IPTV encoder: B-frames, H.265 with Opus, the 192-byte M2TS
//! packets, a constant rate with null packets, two programs.
//! Skipped when FFmpeg is absent (a failure where `OXRTC_NO_SKIP` is set).
// Test code: a failed expectation is a panic by design.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{ffmpeg, free_udp_port, hub, next, skip, subscribe};
use oxrtc_core::frame::validate_avcc;
use oxrtc_core::{Codec, Event, MediaKind, SourceDetail, Stream, Subscription, TrackInfo, Want};
use tokio::process::{Child, Command};

const VIDEO_IN: [&str; 4] = ["-f", "lavfi", "-i", "testsrc2=size=320x240:rate=25"];
const SOUND_IN: [&str; 4] = ["-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000"];

const H264: &[&str] = &["-c:v", "libx264", "-preset", "ultrafast", "-g", "25", "-bf", "2", "-pix_fmt", "yuv420p"];
const AAC: &[&str] = &["-c:a", "aac", "-b:a", "64k"];
const HEVC: &[&str] =
    &["-c:v", "libx265", "-x265-params", "log-level=error:keyint=25:bframes=2", "-pix_fmt", "yuv420p"];
const OPUS: &[&str] = &["-c:a", "libopus", "-b:a", "48k"];

/// FFmpeg writing real-time MPEG-TS for `seconds` to `url`.
fn start(seconds: u32, codecs: &[&str], muxer: &[&str], url: &str) -> Child {
    let mut args: Vec<String> = ["-hide_banner", "-loglevel", "error", "-nostdin", "-re"].map(str::to_owned).to_vec();
    for input in [VIDEO_IN, SOUND_IN] {
        args.extend(["-t".to_owned(), seconds.to_string()]);
        args.extend(input.map(str::to_owned));
    }
    args.extend(codecs.iter().map(|s| (*s).to_owned()));
    args.extend(["-f".to_owned(), "mpegts".to_owned()]);
    args.extend(muxer.iter().map(|s| (*s).to_owned()));
    args.push(url.to_owned());
    Command::new(ffmpeg().unwrap()).args(&args).kill_on_drop(true).spawn().unwrap()
}

fn detail(stream: &Arc<Stream>) -> SourceDetail {
    stream.snapshot().sources[0].detail.clone().expect("a running source has a detail")
}

#[derive(Default, Debug)]
struct Seen {
    tracks: Vec<(MediaKind, Codec)>,
    video: u64,
    audio: u64,
    keyframes: u64,
    first_is_key: bool,
    /// Whether presentation times of the video ever went back (B-frames).
    reordered: bool,
}

async fn read(sub: &mut Subscription, video: u64, audio: u64) -> Seen {
    let (mut seen, mut tracks): (Seen, Vec<TrackInfo>) = (Seen::default(), Vec::new());
    let mut last = [i64::MIN; 8];
    while seen.video < video || seen.audio < audio {
        match next(sub).await {
            Event::Tracks(t) => {
                seen.tracks = t.iter().map(|t| (t.kind, t.codec)).collect();
                tracks = t.to_vec();
            }
            Event::Discontinuity => {}
            Event::Frame { track, frame } => {
                if tracks[track].kind == MediaKind::Video {
                    validate_avcc(&frame.data).expect("not AVCC");
                    if seen.video == 0 {
                        seen.first_is_key = frame.keyframe;
                    }
                    seen.keyframes += u64::from(frame.keyframe);
                    seen.video += 1;
                    seen.reordered |= frame.pts < last[track];
                } else {
                    seen.audio += 1;
                    assert!(frame.pts >= last[track], "audio times went back");
                }
                last[track] = frame.pts;
            }
        }
    }
    seen
}

/// One run: a source on a free port, FFmpeg pushing, `video` pictures and
/// `audio` sound frames read.
async fn run(
    url_tail: &str,
    codecs: &[&str],
    muxer: &[&str],
    pkt_size: u32,
    video: u64,
    audio: u64,
) -> Option<(Seen, SourceDetail)> {
    ffmpeg()?;
    let port = free_udp_port();
    let hub = hub(8);
    let stream = hub.upsert("ts", &[format!("udp://127.0.0.1:{port}{url_tail}")]).unwrap();
    let reading = tokio::spawn({
        let stream = stream.clone();
        async move {
            let mut sub = subscribe(&stream, &Want::all()).await;
            read(&mut sub, video, audio).await
        }
    });
    let mut child = start(8, codecs, muxer, &format!("udp://127.0.0.1:{port}?pkt_size={pkt_size}"));
    let seen = reading.await.unwrap();
    let detail = detail(&stream);
    let _ = child.kill().await;
    Some((seen, detail))
}

fn codecs(video: &[&str], audio: &[&str]) -> Vec<String> {
    let mut all: Vec<String> = ["-map", "0:v", "-map", "1:a"].map(str::to_owned).to_vec();
    all.extend(video.iter().chain(audio).map(|s| (*s).to_owned()));
    all
}

fn refs(v: &[String]) -> Vec<&str> {
    v.iter().map(String::as_str).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn h264_with_b_frames_and_aac() {
    let args = codecs(H264, AAC);
    let Some((seen, detail)) = run("", &refs(&args), &[], 1316, 50, 100).await else { return skip("FFmpeg is absent") };
    assert_eq!(seen.tracks, [(MediaKind::Video, Codec::H264), (MediaKind::Audio, Codec::Aac)], "{seen:?}");
    assert!(seen.first_is_key && seen.keyframes >= 2, "{seen:?}");
    assert!(seen.reordered, "the B-frames' times come back in decode order: {seen:?}");
    assert_eq!(detail.lost, 0, "{detail:?}");
    assert_eq!(detail.udp.unwrap().dropped, 0, "{detail:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hevc_and_opus() {
    let args = codecs(HEVC, OPUS);
    let Some((seen, detail)) = run("", &refs(&args), &[], 1316, 40, 80).await else { return skip("FFmpeg is absent") };
    assert_eq!(seen.tracks, [(MediaKind::Video, Codec::H265), (MediaKind::Audio, Codec::Opus)], "{seen:?}");
    assert!(seen.first_is_key, "{seen:?}");
    assert_eq!(detail.lost, 0, "{detail:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_192_byte_packets_of_m2ts() {
    // FFmpeg's M2TS mode writes AAC and Opus as private data (stream type 6), which no
    // reader takes as sound: the picture alone is the stream.
    let mut args: Vec<String> = ["-map", "0:v"].map(str::to_owned).to_vec();
    args.extend(H264.iter().map(|s| (*s).to_owned()));
    let Some((seen, detail)) = run("", &refs(&args), &["-mpegts_m2ts_mode", "1"], 1344, 60, 0).await else {
        return skip("FFmpeg is absent");
    };
    assert_eq!(seen.tracks, [(MediaKind::Video, Codec::H264)], "{seen:?}");
    assert!(seen.first_is_key && seen.keyframes >= 2, "{seen:?}");
    assert_eq!(detail.lost, 0, "{detail:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_constant_rate_stream_full_of_null_packets() {
    let args = codecs(H264, AAC);
    let Some((seen, detail)) = run("", &refs(&args), &["-muxrate", "4000000"], 1316, 40, 80).await else {
        return skip("FFmpeg is absent");
    };
    assert!(seen.first_is_key, "{seen:?}");
    assert_eq!(detail.lost, 0, "{detail:?}");
    assert!(detail.packets > 200, "the nulls came as datagrams too: {detail:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_program_the_fragment_names_is_the_one_read() {
    let Some(_) = ffmpeg() else { return skip("FFmpeg is absent") };
    let port = free_udp_port();
    let hub = hub(8);
    let stream = hub.upsert("two", &[format!("udp+mpegts://127.0.0.1:{port}#program=2")]).unwrap();
    let reading = tokio::spawn({
        let stream = stream.clone();
        async move {
            let mut sub = subscribe(&stream, &Want::all()).await;
            read(&mut sub, 30, 60).await
        }
    });
    let mut args: Vec<String> = ["-hide_banner", "-loglevel", "error", "-nostdin", "-re"].map(str::to_owned).to_vec();
    let inputs = [
        "testsrc2=size=320x240:rate=25",
        "sine=frequency=440:sample_rate=48000",
        "smptebars=size=160x120:rate=25",
        "sine=frequency=880:sample_rate=48000",
    ];
    for input in inputs {
        args.extend(["-t", "8", "-f", "lavfi", "-i", input].map(str::to_owned));
    }
    args.extend(
        [
            "-map",
            "0:v",
            "-map",
            "1:a",
            "-map",
            "2:v",
            "-map",
            "3:a",
            "-c:v:0",
            "libx264",
            "-c:v:1",
            "libx265",
            "-x265-params",
            "log-level=error",
            "-preset",
            "ultrafast",
            "-g",
            "25",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-b:a",
            "64k",
            "-program",
            "title=One:program_num=1:st=0:st=1",
            "-program",
            "title=Two:program_num=2:st=2:st=3",
            "-f",
            "mpegts",
        ]
        .map(str::to_owned),
    );
    args.push(format!("udp://127.0.0.1:{port}?pkt_size=1316"));
    let mut child = Command::new(ffmpeg().unwrap()).args(&args).kill_on_drop(true).spawn().unwrap();
    let seen = reading.await.unwrap();
    // Program 1 is H.264 and program 2 is H.265: the second is the one read.
    assert_eq!(seen.tracks, [(MediaKind::Video, Codec::H265), (MediaKind::Audio, Codec::Aac)], "{seen:?}");
    let _ = child.kill().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_source_that_waits_has_no_tracks_and_no_error() {
    let port = free_udp_port();
    let hub = hub(8);
    let stream = hub.upsert("idle", &[format!("udp://127.0.0.1:{port}")]).unwrap();
    let waiting = tokio::time::timeout(Duration::from_secs(2), subscribe(&stream, &Want::all())).await;
    assert!(waiting.is_err(), "nothing is announced before a sender talks");
    assert!(stream.snapshot().sources[0].last_error.is_none());
}
