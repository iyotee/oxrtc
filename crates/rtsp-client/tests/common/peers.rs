//! The reference servers as peers of a test: go2rtc 1.9.15 and MediaMTX 1.21.3
//! on free loopback ports, each serving FFmpeg's test pattern. A test skips
//! itself (fails where `OXRTC_NO_SKIP` is set) when a binary is missing:
//! `OXRTC_GO2RTC`, `OXRTC_MEDIAMTX`, `OXRTC_FFMPEG`.
#![allow(dead_code, missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use tokio::process::{Child, Command};

const DEFAULT_FFMPEG: &str = "C:/ProgramData/chocolatey/lib/ffmpeg/tools/ffmpeg/bin/ffmpeg.exe";

fn binary(variable: &str, default: Option<&str>) -> Option<PathBuf> {
    let path = std::env::var_os(variable).map(PathBuf::from).or_else(|| default.map(PathBuf::from))?;
    path.is_file().then_some(path).or_else(|| {
        super::skip(&format!("{variable} is not set to a program on this machine"));
        None
    })
}

/// A directory of one peer, removed when it ends.
pub struct Dir(pub PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("oxrtc-peer-{name}-{}-{}", std::process::id(), super::free_port()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn listens(port: u16) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    while tokio::net::TcpStream::connect(("127.0.0.1", port)).await.is_err() {
        assert!(tokio::time::Instant::now() < deadline, "nothing listens on {port}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn spawn(program: &PathBuf, args: &[&str], dir: &PathBuf) -> Child {
    Command::new(program)
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap()
}

/// A go2rtc with `streams` (YAML lines, two spaces deep) and RTSP on a free port.
pub struct Go2rtc {
    _child: Child,
    _dir: Dir,
    pub rtsp: u16,
    pub api: u16,
}

impl Go2rtc {
    pub async fn start(streams: &str) -> Option<Self> {
        let go2rtc = binary("OXRTC_GO2RTC", None)?;
        let ffmpeg = binary("OXRTC_FFMPEG", Some(DEFAULT_FFMPEG))?;
        let [api, rtsp, webrtc, srtp] = [(); 4].map(|()| super::free_port());
        let dir = Dir::new("go2rtc");
        let config = format!(
            "api:\n  listen: \"127.0.0.1:{api}\"\nrtsp:\n  listen: \"127.0.0.1:{rtsp}\"\n\
             webrtc:\n  listen: \"127.0.0.1:{webrtc}\"\nsrtp:\n  listen: \"127.0.0.1:{srtp}\"\n\
             ffmpeg:\n  bin: \"{}\"\nstreams:\n{streams}",
            ffmpeg.display().to_string().replace('\\', "/")
        );
        std::fs::write(dir.0.join("go2rtc.yaml"), config).unwrap();
        let child = spawn(&go2rtc, &["-config", "go2rtc.yaml"], &dir.0);
        listens(rtsp).await;
        Some(Self { _child: child, _dir: dir, rtsp, api })
    }
}

/// A MediaMTX with RTSP over TCP alone, and FFmpeg publishing the test pattern as `cam`.
pub struct MediaMtx {
    _child: Child,
    _publisher: Child,
    _dir: Dir,
    pub rtsp: u16,
}

impl MediaMtx {
    pub async fn start() -> Option<Self> {
        let mediamtx = binary("OXRTC_MEDIAMTX", None)?;
        let ffmpeg = binary("OXRTC_FFMPEG", Some(DEFAULT_FFMPEG))?;
        let rtsp = super::free_port();
        let dir = Dir::new("mediamtx");
        let off = ["api", "metrics", "pprof", "playback", "rtmp", "hls", "webrtc", "srt", "moq"]
            .map(|protocol| format!("{protocol}: no\n"))
            .concat();
        let config = format!("{off}rtspTransports: [tcp]\nrtspAddress: 127.0.0.1:{rtsp}\npaths:\n  cam:\n");
        std::fs::write(dir.0.join("mediamtx.yml"), config).unwrap();
        let child = spawn(&mediamtx, &["mediamtx.yml"], &dir.0);
        listens(rtsp).await;
        let target = format!("rtsp://127.0.0.1:{rtsp}/cam");
        let publisher = spawn(
            &ffmpeg,
            &[
                "-v",
                "error",
                "-re",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=640x360:rate=25",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-g",
                "25",
                "-preset",
                "ultrafast",
                "-f",
                "rtsp",
                "-rtsp_transport",
                "tcp",
                &target,
            ],
            &dir.0,
        );
        Some(Self { _child: child, _publisher: publisher, _dir: dir, rtsp })
    }
}
