//! The reference servers of the pull tests, started on the loopback address
//! with their own configuration and a real FFmpeg camera: MediaMTX 1.21.3,
//! go2rtc 1.9.15 and the pictures FFmpeg decodes with `-xerror`. The binaries
//! are `OXRTC_MEDIAMTX` and `OXRTC_GO2RTC`; a test skips itself without them,
//! and fails where `OXRTC_NO_SKIP` is set.
#![allow(dead_code, missing_docs)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;
use tokio::process::{Child, Command};

use super::{ffmpeg_path, skip};

pub fn binary(variable: &str, default: &str) -> Option<PathBuf> {
    let path = PathBuf::from(std::env::var(variable).unwrap_or_else(|_| default.to_owned()));
    if path.is_file() {
        return Some(path);
    }
    skip(&format!("{variable} is not a file: {}", path.display()));
    None
}

/// A port free for TCP and UDP just now.
pub fn free_port() -> u16 {
    loop {
        let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = tcp.local_addr().unwrap().port();
        if std::net::UdpSocket::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
}

/// A child process with its own directory and log, killed when dropped.
pub struct Proc {
    _child: Child,
    pub dir: PathBuf,
}

impl Drop for Proc {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let log = std::fs::read_to_string(self.dir.join("log.txt")).unwrap_or_default();
            eprintln!("--- {}:\n{}", self.dir.display(), log.chars().take(4000).collect::<String>());
        }
    }
}

pub fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("oxrtc-pull-{name}-{}-{}", std::process::id(), free_port()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

pub fn spawn(mut command: Command, dir: PathBuf) -> Proc {
    let log = std::fs::File::create(dir.join("log.txt")).unwrap();
    let child = command
        .current_dir(&dir)
        .stdin(Stdio::null())
        .stdout(log.try_clone().unwrap())
        .stderr(log)
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    Proc { _child: child, dir }
}

pub async fn wait_tcp(port: u16) {
    // 60 s: MediaMTX took 20 s to read its configuration on this PC while other runs were busy.
    wait_tcp_within(port, Duration::from_secs(60)).await;
}

/// [`wait_tcp`], giving up after `within` of time and not of attempts: a refused
/// connection costs about two seconds on Windows, so a server that had exited
/// (its port taken between the probe and its start) held a suite for 40 minutes.
pub async fn wait_tcp_within(port: u16, within: Duration) {
    let deadline = tokio::time::Instant::now() + within;
    while tokio::time::Instant::now() < deadline {
        let attempt = TcpStream::connect(("127.0.0.1", port));
        if matches!(tokio::time::timeout(Duration::from_secs(1), attempt).await, Ok(Ok(_))) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("nothing listens on {port}");
}

/// MediaMTX with its RTSP and WebRTC listeners on loopback; returns the RTSP
/// port and the WebRTC HTTP port.
pub async fn mediamtx(binary: PathBuf) -> (Proc, u16, u16) {
    let (proc, ports) = mediamtx_with(binary, "", false).await;
    (proc, ports.rtsp, ports.http)
}

/// The ports of a MediaMTX started by [`mediamtx_with`].
pub struct MtxPorts {
    pub rtsp: u16,
    pub http: u16,
    /// Its control API (`/v3/webrtcsessions/list`), 0 when not asked for.
    pub api: u16,
}

/// MediaMTX on loopback with `extra` lines of configuration after the
/// defaults of the tests (a later key replaces an earlier one only in YAML
/// that the caller keeps free of duplicates: give keys the defaults do not
/// set, and `paths:` is the last block of the defaults, so `extra` is placed
/// before it).
pub async fn mediamtx_with(binary: PathBuf, extra: &str, api: bool) -> (Proc, MtxPorts) {
    let [rtsp, http, udp, api_port] = [(); 4].map(|()| free_port());
    let off = ["metrics", "pprof", "playback", "hls", "rtmp", "srt", "moq"].map(|p| format!("{p}: no\n")).concat();
    let api_line = if api { format!("api: yes\napiAddress: 127.0.0.1:{api_port}\n") } else { "api: no\n".to_owned() };
    let config = format!(
        "{off}{api_line}rtspTransports: [tcp]\nrtspAddress: 127.0.0.1:{rtsp}\nwebrtcAddress: 127.0.0.1:{http}\n\
         webrtcLocalUDPAddress: 127.0.0.1:{udp}\nwebrtcLocalTCPAddress: ''\nwebrtcIPsFromInterfaces: no\n\
         webrtcAdditionalHosts: [127.0.0.1]\n{extra}paths:\n  cam:\n"
    );
    let dir = scratch("mediamtx");
    let file = dir.join("mediamtx.yml");
    std::fs::write(&file, config).unwrap();
    let mut command = Command::new(binary);
    command.arg(&file);
    let proc = spawn(command, dir);
    wait_tcp(rtsp).await;
    wait_tcp(http).await;
    (proc, MtxPorts { rtsp, http, api: if api { api_port } else { 0 } })
}

/// go2rtc with its API and WebRTC listeners on loopback, `cam` read from
/// `source`; returns the API port.
pub async fn go2rtc(binary: PathBuf, source: &str) -> (Proc, u16) {
    go2rtc_with(binary, source, "").await
}

/// go2rtc as [`go2rtc`], with `api_extra` inside its `api:` block
/// (`, username: \"u\", password: \"p\"`).
pub async fn go2rtc_with(binary: PathBuf, source: &str, api_extra: &str) -> (Proc, u16) {
    let [api, webrtc] = [(); 2].map(|()| free_port());
    let config = format!(
        "api: {{listen: \"127.0.0.1:{api}\"{api_extra}}}\nrtsp: {{listen: \"\"}}\nsrtp: {{listen: \"\"}}\n\
         webrtc: {{listen: \"127.0.0.1:{webrtc}\", candidates: [\"127.0.0.1:{webrtc}\"]}}\n\
         streams:\n  cam: {source}\n"
    );
    let dir = scratch("go2rtc");
    let file = dir.join("go2rtc.yaml");
    std::fs::write(&file, config).unwrap();
    let mut command = Command::new(binary);
    command.arg("-config").arg(&file);
    let proc = spawn(command, dir);
    wait_tcp(api).await;
    // go2rtc opens its API before its modules have registered their message handlers (measured with its trace
    // log: the WebRTC module, which lists every network interface first, registers `webrtc/offer` about a
    // second after the API listens on this PC) and a message that arrives in between is dropped without a word.
    // Its WebRTC listener is the last thing that module does.
    wait_tcp(webrtc).await;
    (proc, api)
}

/// A real camera: FFmpeg's test picture and a tone, H.264 and Opus, one
/// keyframe a second, published over RTSP.
pub fn ffmpeg_camera(rtsp: u16) -> Proc {
    let dir = scratch("camera");
    let mut command = Command::new(ffmpeg_path());
    command
        .args(["-hide_banner", "-loglevel", "error", "-re", "-f", "lavfi", "-i", "testsrc=size=640x360:rate=25"])
        .args(["-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000"])
        .args(["-c:v", "libx264", "-preset", "ultrafast", "-tune", "zerolatency", "-g", "25", "-bf", "0"])
        .args(["-pix_fmt", "yuv420p", "-c:a", "libopus", "-ar", "48000", "-ac", "2"])
        .args(["-f", "rtsp", "-rtsp_transport", "tcp"])
        .arg(format!("rtsp://127.0.0.1:{rtsp}/cam"));
    spawn(command, dir)
}

/// FFmpeg decodes the pictures with `-xerror`: any error line fails it.
pub async fn decode(annex_b: &[u8]) -> usize {
    let mut child = Command::new(ffmpeg_path())
        .args(["-hide_banner", "-loglevel", "error", "-xerror", "-f", "h264", "-i", "-", "-f", "null", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let data = annex_b.to_vec();
    let feed = tokio::spawn(async move { stdin.write_all(&data).await });
    let output = child.wait_with_output().await.unwrap();
    let _ = feed.await;
    assert!(output.status.success(), "ffmpeg: {}", String::from_utf8_lossy(&output.stderr));
    assert!(output.stderr.is_empty(), "ffmpeg: {}", String::from_utf8_lossy(&output.stderr));
    60
}

pub fn binary_mtx() -> Option<PathBuf> {
    binary("OXRTC_MEDIAMTX", "K:/LABS/CascadeProjects/bench-bin/mediamtx-v1.21.3/mediamtx.exe")
}
