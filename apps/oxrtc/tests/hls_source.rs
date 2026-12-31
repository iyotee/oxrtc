//! HLS as a source, read by oxrtc itself (HSEN3): FFmpeg packages a live
//! fragmented MP4 window, a small origin serves it, oxrtc reads the playlist
//! and a viewer decodes what comes out. What oxrtc gives over RTSP is decoded
//! and held, picture by picture, against what the origin's segments decode to:
//! none skipped, none repeated. Skipped (and passed) when FFmpeg or go2rtc is
//! absent.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use common::hls_origin::HlsOrigin;
use common::launch::{API_PASS, API_USER, Ports, wait_healthy};
use common::*;
use tokio::process::{Child, Command};

/// A live window of six 1 s segments of 25 pictures a second; no segment is
/// deleted, so that all the origin ever had can be decoded afterwards.
async fn package(tools: &Tools, dir: &Path) -> Child {
    let args = "-hide_banner -v error -re -f lavfi -i testsrc2=size=640x360:rate=25 -f lavfi -i \
                sine=frequency=440:sample_rate=48000 -t 90 -c:v libx264 -preset ultrafast -tune zerolatency \
                -g 25 -keyint_min 25 -sc_threshold 0 -pix_fmt yuv420p -c:a aac -b:a 64k -ac 1 -f hls -hls_time 1 \
                -hls_list_size 6 -hls_flags independent_segments -hls_segment_type fmp4 \
                -hls_segment_filename seg%d.m4s index.m3u8";
    let log = std::fs::File::create(dir.join("packager.log")).unwrap();
    let child = Command::new(&tools.ffmpeg)
        .args(args.split_whitespace())
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log)
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let text = std::fs::read_to_string(dir.join("index.m3u8")).unwrap_or_default();
        if text.matches("#EXTINF").count() >= 3 {
            return child;
        }
        assert!(Instant::now() < deadline, "the packager wrote no playlist in 20 s");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// The checksum of every picture `input` decodes to, in order.
async fn decoded(tools: &Tools, input: &[&str], frames: &str) -> Vec<String> {
    let mut args = vec!["-hide_banner", "-v", "error"];
    args.extend_from_slice(input);
    args.extend(["-map", "0:v:0", "-frames:v", frames, "-fps_mode", "passthrough", "-f", "framemd5", "-"]);
    let run = Command::new(&tools.ffmpeg).args(&args).stdin(Stdio::null()).kill_on_drop(true).output();
    let out = tokio::time::timeout(Duration::from_secs(60), run).await.expect("FFmpeg ends").unwrap();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.rsplit(',').next().map(|h| h.trim().to_owned()))
        .collect()
}

/// What the origin's segments decode to, the init segment first.
async fn original(tools: &Tools, dir: &Path) -> Vec<String> {
    let mut whole = std::fs::read(dir.join("init.mp4")).unwrap();
    for n in 0.. {
        match std::fs::read(dir.join(format!("seg{n}.m4s"))) {
            Ok(segment) => whole.extend(segment),
            Err(_) => break,
        }
    }
    let path = dir.join("original.mp4");
    std::fs::write(&path, whole).unwrap();
    decoded(tools, &["-i", &path.display().to_string()], "100000").await
}

fn config(dir: &Path, tools: &Tools, ports: &Ports, source: &str) -> PathBuf {
    let text = format!(
        "api:\n  listen: \"127.0.0.1:{api}\"\n  username: \"{API_USER}\"\n  password: \"{API_PASS}\"\n\
         rtsp:\n  listen: \"127.0.0.1:{rtsp}\"\n\
         webrtc:\n  listen: \"127.0.0.1:{webrtc}\"\n  candidates: []\n\
         ffmpeg:\n  bin: \"{ffmpeg}\"\n\
         log:\n  level: info\n\
         streams:\n  cam: [\"{source}\"]\n",
        api = ports.api,
        rtsp = ports.rtsp,
        webrtc = ports.webrtc,
        ffmpeg = tools.ffmpeg.display(),
    );
    let path = dir.join("oxrtc.yaml");
    std::fs::write(&path, text).unwrap();
    path
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_live_fmp4_playlist_reaches_a_viewer_picture_for_picture() {
    let Some(tools) = Tools::find() else { return };
    let dir = temp_dir("hls-native");
    let origin = HlsOrigin::serve(&dir).await;
    let packager = package(&tools, &dir).await;
    let ports = Ports::free();
    let oxrtc = Oxrtc::start(&config(&dir, &tools, &ports, &origin.url("index.m3u8")));
    wait_healthy(ports.api()).await;

    let played =
        whep::play_as(ports.api(), (API_USER, API_PASS), "cam", None, false, 50, Duration::from_secs(40)).await;
    assert_eq!(played.status, 201, "{played:?}");
    assert!(played.connected && played.video_frames >= 50, "{played:?}");
    assert_eq!(played.first_keyframe_at, Some(0), "the first picture is a keyframe: {played:?}");

    // Ten seconds of what a player of the stream gets, across segments and
    // reloads of the playlist.
    let url = format!("rtsp://{API_USER}:{API_PASS}@127.0.0.1:{}/cam", ports.rtsp);
    let began = Instant::now();
    let got = decoded(&tools, &["-rtsp_transport", "tcp", "-i", &url], "250").await;
    let took = began.elapsed();
    assert_eq!(got.len(), 250, "ten seconds of pictures");
    assert!(took >= Duration::from_secs(7), "a camera's pace, not a segment's: {took:?}");
    drop(oxrtc);
    let whole = original(&tools, &dir).await;
    let start = whole.iter().position(|h| *h == got[0]).expect("the first picture is one of the origin's");
    assert_eq!(&whole[start..start + got.len()], got.as_slice(), "a picture skipped or repeated");
    assert!(origin.seen.count("index.m3u8") >= 4 && origin.seen.count("init.mp4") >= 1, "{:?}", origin.seen.paths);

    drop(packager);
    drop(origin);
    remove_dir(&dir).await;
}
