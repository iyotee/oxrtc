//! What the tests of a real server share: the programs, a scratch directory, a
//! child process, FFmpeg's test pattern and a frame reader (`udp_real.rs`,
//! `auto_real.rs`).
#![allow(dead_code, missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use oxrtc_core::{ConsumerTag, Event, Stream, Want};
use tokio::process::{Child, Command};

pub const DEFAULT_FFMPEG: &str = "C:/ProgramData/chocolatey/lib/ffmpeg/tools/ffmpeg/bin/ffmpeg.exe";
pub const DEFAULT_MEDIAMTX: &str = "K:/LABS/CascadeProjects/bench-bin/mediamtx-v1.21.3/mediamtx.exe";

pub fn program(var: &str, default: &str) -> Option<PathBuf> {
    let path = std::env::var_os(var).map_or_else(|| PathBuf::from(default), PathBuf::from);
    if path.is_file() {
        Some(path)
    } else {
        super::skip(&format!("{} not found (set {var})", path.display()));
        None
    }
}

/// A directory of its own, removed when dropped.
pub struct Scratch(pub PathBuf);

impl Scratch {
    pub fn new(what: &str) -> Self {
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

pub fn spawn(program: &Path, args: &[String], dir: &Path, log: &str) -> Child {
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
pub fn test_pattern() -> Vec<String> {
    "-re -f lavfi -i testsrc=size=640x360:rate=25 -c:v libx264 -preset ultrafast -tune zerolatency -g 25 -pix_fmt yuv420p"
        .split(' ')
        .map(str::to_owned)
        .collect()
}

/// Reads `frames` frames of the stream; returns each frame's bytes.
pub async fn read_frames(stream: &Arc<Stream>, frames: usize, within: Duration) -> Vec<Vec<u8>> {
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

/// A MediaMTX serving the test pattern on a path `cam`, published by FFmpeg
/// over TCP; both end with it.
pub struct MediaMtx {
    pub scratch: Scratch,
    /// Its RTSP port (TCP).
    pub port: u16,
    _server: Child,
    _camera: Child,
}

/// Starts MediaMTX with `rtspTransports: transports` (`[tcp]` answers 461 to
/// a UDP SETUP, `[udp, tcp]` serves both) and the pattern on `cam`.
pub async fn mediamtx_with_pattern(mediamtx: &Path, ffmpeg: &Path, transports: &str, what: &str) -> MediaMtx {
    let scratch = Scratch::new(what);
    let tcp = super::free_port();
    let (rtp, rtcp) = super::udp_camera::udp_pair().await;
    let (rtp_port, rtcp_port) = (rtp.local_addr().unwrap().port(), rtcp.local_addr().unwrap().port());
    drop((rtp, rtcp));
    let config = format!(
        "logLevel: info\napi: no\nmetrics: no\npprof: no\nplayback: no\nrtmp: no\nhls: no\nwebrtc: no\nsrt: no\nmoq: no\n\
         rtsp: yes\nrtspTransports: {transports}\nrtspAddress: 127.0.0.1:{tcp}\nrtpAddress: 127.0.0.1:{rtp_port}\n\
         rtcpAddress: 127.0.0.1:{rtcp_port}\npaths:\n  cam:\n"
    );
    std::fs::write(scratch.0.join("mediamtx.yml"), config).unwrap();
    let server = spawn(mediamtx, &["mediamtx.yml".into()], &scratch.0, "mediamtx.log");
    tokio::time::sleep(Duration::from_secs(2)).await;
    let mut args: Vec<String> = vec!["-v".into(), "error".into()];
    args.extend(test_pattern());
    args.extend(["-f", "rtsp", "-rtsp_transport", "tcp", &format!("rtsp://127.0.0.1:{tcp}/cam")].map(str::to_owned));
    let camera = spawn(ffmpeg, &args, &scratch.0, "ffmpeg.log");
    tokio::time::sleep(Duration::from_secs(3)).await;
    MediaMtx { scratch, port: tcp, _server: server, _camera: camera }
}
