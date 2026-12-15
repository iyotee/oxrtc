//! F13C2 on the real path: the client reads UDP from MediaMTX 1.21.3 (gortsplib's
//! server), and what it reads over UDP is what it reads over TCP, frame for
//! frame. (FFmpeg 8.0.1 cannot be a second camera: `-rtsp_flags listen` only
//! receives a publication, it never serves a reader.) Skipped when a program is
//! absent (a failure where `OXRTC_NO_SKIP` is set, as in CI); MediaMTX is
//! `OXRTC_MEDIAMTX`, FFmpeg `OXRTC_FFMPEG`.
// Test code: a failed expectation is a panic by design.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use common::udp_camera::udp_pair;
use oxrtc_core::{ConsumerTag, Event, Stream, Want};
use oxrtc_rtsp_client::RtspClientConfig;
use tokio::process::{Child, Command};

const DEFAULT_FFMPEG: &str = "C:/ProgramData/chocolatey/lib/ffmpeg/tools/ffmpeg/bin/ffmpeg.exe";
const DEFAULT_MEDIAMTX: &str = "K:/LABS/CascadeProjects/bench-bin/mediamtx-v1.21.3/mediamtx.exe";

fn program(var: &str, default: &str) -> Option<PathBuf> {
    let path = std::env::var_os(var).map_or_else(|| PathBuf::from(default), PathBuf::from);
    if path.is_file() {
        Some(path)
    } else {
        common::skip(&format!("{} not found (set {var})", path.display()));
        None
    }
}

/// A directory of its own, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(what: &str) -> Self {
        static DRAWS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let draw = DRAWS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("oxrtc-udp-real-{what}-{}-{draw}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn spawn(program: &Path, args: &[String], dir: &Path, log: &str) -> Child {
    Command::new(program)
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(std::fs::File::create(dir.join(log)).unwrap())
        .stderr(Stdio::from(std::fs::File::create(dir.join(format!("{log}.err"))).unwrap()))
        .kill_on_drop(true)
        .spawn()
        .unwrap()
}

/// The video FFmpeg makes up: 25 fps, a keyframe every second.
fn test_pattern() -> Vec<String> {
    "-re -f lavfi -i testsrc=size=640x360:rate=25 -c:v libx264 -preset ultrafast -tune zerolatency -g 25 -pix_fmt yuv420p"
        .split(' ')
        .map(str::to_owned)
        .collect()
}

/// Reads `frames` frames of the stream; returns each frame's bytes.
async fn read_frames(stream: &Arc<Stream>, frames: usize, within: Duration) -> Vec<Vec<u8>> {
    let want = Want::from_query("video").unwrap();
    let deadline = tokio::time::Instant::now() + within;
    let mut sub = loop {
        match stream.subscribe(&want, ConsumerTag::new("t")).await {
            Ok(sub) => break sub,
            Err(_) if tokio::time::Instant::now() < deadline => tokio::time::sleep(Duration::from_millis(100)).await,
            Err(e) => panic!("no subscription: {e:?}"),
        }
    };
    let mut out = Vec::new();
    while out.len() < frames {
        match tokio::time::timeout_at(deadline, sub.recv()).await {
            Ok(Ok(Event::Frame { frame, .. })) => out.push(frame.data.to_vec()),
            Ok(Ok(_)) => {}
            other => panic!("after {} of {frames} frames: {other:?}", out.len()),
        }
    }
    out
}

#[tokio::test]
async fn mediamtx_serves_udp_and_the_frames_equal_those_read_over_tcp() {
    let (Some(mediamtx), Some(ffmpeg)) =
        (program("OXRTC_MEDIAMTX", DEFAULT_MEDIAMTX), program("OXRTC_FFMPEG", DEFAULT_FFMPEG))
    else {
        return;
    };
    let scratch = Scratch::new("mtx");
    let tcp = common::free_port();
    let (rtp, rtcp) = udp_pair().await;
    let (rtp_port, rtcp_port) = (rtp.local_addr().unwrap().port(), rtcp.local_addr().unwrap().port());
    drop((rtp, rtcp));
    let config = format!(
        "logLevel: info\napi: no\nmetrics: no\npprof: no\nplayback: no\nrtmp: no\nhls: no\nwebrtc: no\nsrt: no\nmoq: no\n\
         rtsp: yes\nrtspTransports: [udp, tcp]\nrtspAddress: 127.0.0.1:{tcp}\nrtpAddress: 127.0.0.1:{rtp_port}\n\
         rtcpAddress: 127.0.0.1:{rtcp_port}\npaths:\n  cam:\n"
    );
    std::fs::write(scratch.0.join("mediamtx.yml"), config).unwrap();
    let _server = spawn(&mediamtx, &["mediamtx.yml".into()], &scratch.0, "mediamtx.log");
    tokio::time::sleep(Duration::from_secs(2)).await;
    let mut args: Vec<String> = vec!["-v".into(), "error".into()];
    args.extend(test_pattern());
    args.extend(["-f", "rtsp", "-rtsp_transport", "tcp", &format!("rtsp://127.0.0.1:{tcp}/cam")].map(str::to_owned));
    let _camera = spawn(&ffmpeg, &args, &scratch.0, "ffmpeg.log");
    tokio::time::sleep(Duration::from_secs(3)).await;

    let hub = common::hub_with(RtspClientConfig::default());
    let by_tcp = hub.upsert("by_tcp", &[format!("rtsp://127.0.0.1:{tcp}/cam#transport=tcp")]).unwrap();
    let tcp_reader = {
        let stream = by_tcp.clone();
        tokio::spawn(async move { read_frames(&stream, 200, Duration::from_secs(30)).await })
    };
    tokio::time::sleep(Duration::from_secs(1)).await;
    let by_udp = hub.upsert("by_udp", &[format!("rtsp://127.0.0.1:{tcp}/cam#transport=udp")]).unwrap();
    let udp_frames = read_frames(&by_udp, 100, Duration::from_secs(30)).await;
    let detail = by_udp.snapshot().sources[0].detail.clone().unwrap();
    let tcp_frames = tcp_reader.await.unwrap();

    assert_eq!((detail.transport.as_deref(), detail.protocol.as_deref()), (Some("udp"), Some("rtsp+udp")));
    assert_eq!(detail.lost, 0, "loopback loses nothing: {detail:?}");
    // Both read the same live publication: a frame read over UDP is, byte for
    // byte, one read over TCP (the two start at different moments, so the
    // first of each may be one the other never saw).
    let seen: BTreeSet<&Vec<u8>> = tcp_frames.iter().collect();
    let shared = udp_frames.iter().filter(|f| seen.contains(f)).count();
    assert!(
        shared + 3 >= udp_frames.len(),
        "{shared} of {} frames read over UDP were read over TCP too",
        udp_frames.len()
    );
    // MediaMTX itself says which transport its reader took.
    let log = std::fs::read_to_string(scratch.0.join("mediamtx.log")).unwrap_or_default();
    assert!(log.contains("with UDP"), "MediaMTX did not serve UDP: {log}");
}
