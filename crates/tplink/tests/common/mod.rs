//! Shared by the tests that run real programs: FFmpeg's canned MPEG-TS, a
//! go2rtc 1.9.15 on free ports, FFmpeg and ffprobe reading what go2rtc serves.
// Test code: a failed expectation is a panic by design.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing, dead_code)]

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::Duration;

use tokio::process::{Child, Command};

const DEFAULT_FFMPEG: &str = "C:/ProgramData/chocolatey/lib/ffmpeg/tools/ffmpeg/bin/ffmpeg.exe";
const DEFAULT_FFPROBE: &str = "C:/ProgramData/chocolatey/lib/ffmpeg/tools/ffmpeg/bin/ffprobe.exe";

/// The external programs.
#[derive(Clone)]
pub struct Tools {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
    pub go2rtc: PathBuf,
}

fn on_path(name: &str) -> PathBuf {
    let exe = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).map(|dir| dir.join(&exe)).find(|p| p.is_file()).unwrap_or_else(|| exe.into())
}

/// Says why a test skips itself, and fails it where `OXRTC_NO_SKIP` is set
/// (as in CI): a skipped test passes and prints nothing.
pub fn skip(why: &str) {
    assert!(std::env::var_os("OXRTC_NO_SKIP").is_none(), "{why}: a skip is a failure where OXRTC_NO_SKIP is set");
    eprintln!("SKIP: {why}");
}

impl Tools {
    /// The programs, or `None` (and a SKIP line) when one is missing.
    pub fn find() -> Option<Self> {
        let var = |name: &str, default: &str| PathBuf::from(std::env::var(name).unwrap_or_else(|_| default.into()));
        let tools = Self {
            ffmpeg: var("OXRTC_FFMPEG", DEFAULT_FFMPEG),
            ffprobe: var("OXRTC_FFPROBE", DEFAULT_FFPROBE),
            go2rtc: std::env::var_os("OXRTC_GO2RTC").map_or_else(|| on_path("go2rtc"), PathBuf::from),
        };
        for bin in [&tools.ffmpeg, &tools.ffprobe, &tools.go2rtc] {
            if !bin.is_file() {
                skip(&format!("{} not found (set OXRTC_FFMPEG / OXRTC_FFPROBE / OXRTC_GO2RTC)", bin.display()));
                return None;
            }
        }
        Some(tools)
    }

    /// Six seconds of FFmpeg's test pattern as MPEG-TS (H.264, a keyframe
    /// every second, no B-frames), read back as bytes.
    pub async fn canned_ts(&self) -> Vec<u8> {
        let dir = fresh_dir();
        let out = dir.join("canned.ts");
        let made = Command::new(&self.ffmpeg)
            .args(["-v", "error", "-f", "lavfi", "-i", "testsrc2=size=320x240:rate=15", "-t", "6"])
            .args(["-c:v", "libx264", "-pix_fmt", "yuv420p", "-g", "15", "-bf", "0", "-preset", "veryfast"])
            .args(["-f", "mpegts"])
            .arg(&out)
            .stdin(Stdio::null())
            .status()
            .await
            .unwrap();
        assert!(made.success(), "ffmpeg could not make the canned MPEG-TS");
        let bytes = std::fs::read(&out).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(bytes.len() > 188 * 100 && bytes.len().is_multiple_of(188), "{} bytes", bytes.len());
        bytes
    }
}

/// A directory of its own, created with `create_dir` (which refuses a name
/// that exists).
pub fn fresh_dir() -> PathBuf {
    static DRAWS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    loop {
        let draw = DRAWS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("oxrtc-tplink-{}-{draw}", std::process::id()));
        match std::fs::create_dir(&dir) {
            Ok(()) => return dir,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => panic!("cannot create {}: {e}", dir.display()),
        }
    }
}

/// Where the tests draw the ports they write into a configuration: below
/// what a system gives a socket bound to port 0, clear of the ports the
/// owner's NVR listens on.
const DRAWN_PORTS: std::ops::Range<u16> = 22000..27000;
static DRAWN: Mutex<std::collections::BTreeSet<u16>> = Mutex::new(std::collections::BTreeSet::new());

/// A port free for TCP and UDP a moment ago that no test of this process was given.
pub fn free_port() -> u16 {
    use std::hash::{BuildHasher, Hasher};
    for _ in 0..500 {
        let draw = std::collections::hash_map::RandomState::new().build_hasher().finish();
        let port = DRAWN_PORTS.start + u16::try_from(draw % u64::from(DRAWN_PORTS.end - DRAWN_PORTS.start)).unwrap();
        let free = std::net::TcpListener::bind(("127.0.0.1", port)).is_ok()
            && std::net::UdpSocket::bind(("127.0.0.1", port)).is_ok();
        if free && DRAWN.lock().unwrap().insert(port) {
            return port;
        }
    }
    panic!("no free port in 500 draws of {DRAWN_PORTS:?}");
}

/// go2rtc serving one stream, `cam`, from `source`.
pub struct Go2rtc {
    pub child: Child,
    pub api_port: u16,
    pub dir: PathBuf,
    pub rtsp_port: u16,
}

impl Drop for Go2rtc {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
    }
}

impl Go2rtc {
    pub async fn start(tools: &Tools, source: &str) -> Self {
        let [api, rtsp, webrtc, srtp] = [(); 4].map(|()| free_port());
        let dir = fresh_dir();
        let config = format!(
            "api:\n  listen: \"127.0.0.1:{api}\"\n\
             rtsp:\n  listen: \"127.0.0.1:{rtsp}\"\n\
             webrtc:\n  listen: \"127.0.0.1:{webrtc}\"\n\
             srtp:\n  listen: \"127.0.0.1:{srtp}\"\n\
             log:\n  level: debug\n\
             streams:\n  cam: \"{source}\"\n"
        );
        let path = dir.join("go2rtc.yaml");
        std::fs::write(&path, config).unwrap();
        let log = std::fs::File::create(dir.join("go2rtc.log")).unwrap();
        let child = Command::new(&tools.go2rtc)
            .arg("-config")
            .arg(&path)
            .current_dir(&dir)
            .stdin(Stdio::null())
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let me = Self { child, api_port: api, dir, rtsp_port: rtsp };
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while tokio::net::TcpStream::connect(("127.0.0.1", rtsp)).await.is_err() {
            assert!(tokio::time::Instant::now() < deadline, "go2rtc did not listen on {rtsp}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        // The modules after the RTSP server (the vendors' sources among them)
        // are initialised in sequence, and WebRTC's takes over a second: a
        // client that comes before the last one is told "unsupported scheme".
        let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
        while !me.api_get("/api/schemes").await.contains("\"tapo\"") {
            assert!(tokio::time::Instant::now() < deadline, "go2rtc has no tapo source: {}", me.log());
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        me
    }

    /// The body of `GET path` on go2rtc's API, or what could be read of it.
    async fn api_get(&self, path: &str) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let Ok(mut stream) = tokio::net::TcpStream::connect(("127.0.0.1", self.api_port)).await else {
            return String::new();
        };
        let request = format!("GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n");
        if stream.write_all(request.as_bytes()).await.is_err() {
            return String::new();
        }
        let mut body = Vec::new();
        let _ = tokio::time::timeout(Duration::from_secs(3), stream.read_to_end(&mut body)).await;
        String::from_utf8_lossy(&body).into_owned()
    }

    pub fn rtsp_url(&self) -> String {
        format!("rtsp://127.0.0.1:{}/cam", self.rtsp_port)
    }

    /// go2rtc's own log so far.
    pub fn log(&self) -> String {
        std::fs::read_to_string(self.dir.join("go2rtc.log")).unwrap_or_default()
    }

    /// Kills it and removes its directory.
    pub async fn stop(mut self) {
        let _ = self.child.kill().await;
        for _ in 0..50 {
            if std::fs::remove_dir_all(&self.dir).is_ok() || !self.dir.exists() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

/// `codec,width,height` of the first video stream at `url`, by ffprobe.
pub async fn probe_video(tools: &Tools, url: &str) -> String {
    try_probe_video(tools, url).await.expect("ffprobe timed out")
}

/// The same, `None` when ffprobe has not ended within 40 s.
pub async fn try_probe_video(tools: &Tools, url: &str) -> Option<String> {
    let run = Command::new(&tools.ffprobe)
        .args(["-v", "error", "-rtsp_transport", "tcp", "-select_streams", "v:0"])
        .args(["-show_entries", "stream=codec_name,width,height", "-of", "csv=p=0", url])
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(Duration::from_secs(40), run).await.ok()?.unwrap();
    Some(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// Whether FFmpeg decodes `frames` video frames from `url` within 40 s.
pub async fn decodes(tools: &Tools, url: &str, frames: u32) -> bool {
    let run = Command::new(&tools.ffmpeg)
        .args(["-v", "error", "-rtsp_transport", "tcp", "-i", url, "-map", "0:v:0"])
        .args(["-frames:v", &frames.to_string(), "-f", "null", "-"])
        .stdin(Stdio::null())
        .status();
    tokio::time::timeout(Duration::from_secs(40), run).await.expect("ffmpeg timed out").unwrap().success()
}

/// `path` as a string a test can print.
pub fn shown(path: &Path) -> String {
    path.display().to_string()
}
