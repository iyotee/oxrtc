//! A reference server (go2rtc, MediaMTX) run on a configuration of the
//! test's, killed when dropped.
#![allow(dead_code, missing_docs)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::process::{Child, Command};

use super::tools::skip;

pub const DEFAULT_GO2RTC: &str = "K:/LABS/CascadeProjects/bench-bin/go2rtc-1.9.15/go2rtc.exe";
pub const DEFAULT_MEDIAMTX: &str = "K:/LABS/CascadeProjects/bench-bin/mediamtx-v1.21.3/mediamtx.exe";

/// A TCP port that was free a moment ago.
pub fn free_port() -> u16 {
    std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port()
}

pub fn binary(var: &str, default: &str) -> Option<PathBuf> {
    let path = PathBuf::from(std::env::var(var).unwrap_or_else(|_| default.to_owned()));
    if path.is_file() {
        Some(path)
    } else {
        skip(&format!("{} not found (set {var})", path.display()));
        None
    }
}

/// A reference server running on a configuration of the test's, killed when dropped.
pub struct Reference {
    child: Child,
    _dir: tempfile::TempDir,
    pub rtsp_port: u16,
}

impl Reference {
    pub async fn start(
        program: &Path,
        args: impl FnOnce(&Path) -> Vec<String>,
        name: &str,
        text: &str,
        rtsp_port: u16,
    ) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join(name);
        std::fs::write(&config, text).unwrap();
        let child = Command::new(program)
            .args(args(&config))
            .current_dir(dir.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let me = Self { child, _dir: dir, rtsp_port };
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        while tokio::net::TcpStream::connect(("127.0.0.1", rtsp_port)).await.is_err() {
            assert!(tokio::time::Instant::now() < deadline, "the reference did not listen on {rtsp_port}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        me
    }

    pub fn url(&self, path: &str) -> String {
        format!("rtsp://127.0.0.1:{}/{path}", self.rtsp_port)
    }
}

impl Drop for Reference {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
    }
}
