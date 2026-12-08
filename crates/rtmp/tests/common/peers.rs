//! The reference servers as child processes, on free ports.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::net::TcpStream;

#[path = "../../../rtsp-server/tests/common/tools.rs"]
pub mod tools;

fn binary(variable: &str, default: &str) -> Option<PathBuf> {
    let path = PathBuf::from(std::env::var(variable).unwrap_or_else(|_| default.to_owned()));
    if path.is_file() {
        return Some(path);
    }
    tools::skip(&format!("{variable} is not a file: {}", path.display()));
    None
}

pub fn go2rtc() -> Option<PathBuf> {
    binary("OXRTC_GO2RTC", "K:/LABS/CascadeProjects/bench-bin/go2rtc-1.9.15/go2rtc.exe")
}

pub fn mediamtx() -> Option<PathBuf> {
    binary("OXRTC_MEDIAMTX", "K:/LABS/CascadeProjects/bench-bin/mediamtx-v1.21.3/mediamtx.exe")
}

/// A port free just now.
pub fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

/// A reference server running on a configuration of its own, killed when
/// dropped.
pub struct Server {
    _child: tokio::process::Child,
    dir: tempfile::TempDir,
}

/// A failing test shows what the server said.
impl Drop for Server {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let log = std::fs::read_to_string(self.dir.path().join("server.log")).unwrap_or_default();
            eprintln!("--- the server's log:\n{log}");
        }
    }
}

impl Server {
    async fn start(binary: &Path, flag: Option<&str>, name: &str, config: &str, ready: u16) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(name);
        std::fs::write(&file, config).unwrap();
        let mut command = tokio::process::Command::new(binary);
        if let Some(flag) = flag {
            command.arg(flag);
        }
        let log = std::fs::File::create(dir.path().join("server.log")).unwrap();
        let child = command
            .arg(&file)
            .current_dir(dir.path())
            .stdin(Stdio::null())
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        for _ in 0..200 {
            if TcpStream::connect(("127.0.0.1", ready)).await.is_ok() {
                return Self { _child: child, dir };
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("{} does not listen", binary.display());
    }
}

/// go2rtc with an RTSP and an RTMP port and the streams given as YAML lines.
pub async fn start_go2rtc(binary: &Path, streams: &str) -> (Server, u16, u16) {
    let [api, rtsp, rtmp] = [(); 3].map(|()| free_port());
    let config = format!(
        "api: {{listen: \"127.0.0.1:{api}\"}}\nrtsp: {{listen: \"127.0.0.1:{rtsp}\"}}\n\
         rtmp: {{listen: \"127.0.0.1:{rtmp}\"}}\nwebrtc: {{listen: \"\"}}\nsrtp: {{listen: \"\"}}\n\
         streams:\n{streams}"
    );
    // go2rtc's modules start one after another: its RTSP port answers before
    // the RTMP module has registered the `rtmp:` scheme ("unsupported scheme"),
    // so the RTMP port is waited for, and the modules after it a moment more.
    let server = Server::start(binary, Some("-config"), "go2rtc.yaml", &config, rtmp).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    (server, rtsp, rtmp)
}

/// MediaMTX with RTSP over TCP and RTMP alone, and the paths given.
pub async fn start_mediamtx(binary: &Path, paths: &str) -> (Server, u16, u16) {
    let [rtsp, rtmp] = [(); 2].map(|()| free_port());
    let off = ["api", "metrics", "pprof", "playback", "hls", "webrtc", "srt", "moq"]
        .map(|protocol| format!("{protocol}: no\n"))
        .concat();
    let config = format!(
        "{off}rtspTransports: [tcp]\nrtspAddress: 127.0.0.1:{rtsp}\nrtmpAddress: 127.0.0.1:{rtmp}\npaths:\n{paths}"
    );
    let server = Server::start(binary, None, "mediamtx.yml", &config, rtsp).await;
    (server, rtsp, rtmp)
}
