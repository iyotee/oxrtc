//! The peers' processes, the loopback listener and the few lines of RTSP the
//! tunnel tests stand behind the codecs.
#![allow(dead_code)]

pub mod rtsp;

use std::io::Read as _;
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use oxrtc_rtsp_tunnel::head::Expect;
use oxrtc_rtsp_tunnel::{Head, parse_head};

/// The longest any peer is waited for.
pub const TIMEOUT: Duration = Duration::from_secs(30);

pub fn pause() {
    std::thread::sleep(Duration::from_millis(50));
}

/// Says why a test skips itself, and fails it instead where `OXRTC_NO_SKIP`
/// is set, as CI sets it.
pub fn skip(why: &str) {
    assert!(std::env::var_os("OXRTC_NO_SKIP").is_none(), "{why}: a skip is a failure where OXRTC_NO_SKIP is set");
    eprintln!("SKIP: {why}");
}

fn binary(variable: &str, default: &str) -> Option<PathBuf> {
    let path = PathBuf::from(std::env::var(variable).unwrap_or_else(|_| default.into()));
    if path.is_file() {
        return Some(path);
    }
    skip(&format!("{variable} is not a file: {}", path.display()));
    None
}

pub fn ffmpeg() -> Option<PathBuf> {
    binary("OXRTC_FFMPEG", "C:/ProgramData/chocolatey/lib/ffmpeg/tools/ffmpeg/bin/ffmpeg.exe")
}

pub fn go2rtc() -> Option<PathBuf> {
    binary("OXRTC_GO2RTC", "go2rtc")
}

/// A port free just now.
pub fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn timed(stream: TcpStream) -> TcpStream {
    stream.set_nonblocking(false).unwrap();
    stream.set_read_timeout(Some(TIMEOUT)).unwrap();
    stream.set_write_timeout(Some(TIMEOUT)).unwrap();
    stream
}

/// A listener on a free loopback port whose accept does not wait for ever.
pub struct Listener {
    inner: TcpListener,
    pub port: u16,
}

impl Listener {
    pub fn new() -> Self {
        let inner = TcpListener::bind("127.0.0.1:0").unwrap();
        inner.set_nonblocking(true).unwrap();
        let port = inner.local_addr().unwrap().port();
        Self { inner, port }
    }

    pub fn accept(&self) -> TcpStream {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            match self.inner.accept() {
                Ok((stream, _)) => return timed(stream),
                Err(error) => assert!(Instant::now() < deadline, "nobody connected: {error}"),
            }
            pause();
        }
    }
}

/// The next bytes of a connection.
pub fn read_some(stream: &mut TcpStream) -> Vec<u8> {
    let mut chunk = vec![0; 4096];
    let n = stream.read(&mut chunk).unwrap();
    assert!(n > 0, "the peer closed");
    chunk.truncate(n);
    chunk
}

/// The head that opens a connection, and what came after it.
pub fn read_head(stream: &mut TcpStream, expect: Expect) -> (Head, Vec<u8>) {
    let mut bytes = Vec::new();
    loop {
        if let Some((head, used)) = parse_head(&bytes, expect).unwrap() {
            return (head, bytes.split_off(used));
        }
        bytes.extend(read_some(stream));
    }
}

/// A peer's process, killed when the test ends.
pub struct Process(Child);

impl Process {
    pub fn start(binary: &PathBuf, args: &[&str]) -> Self {
        let child = Command::new(binary)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        Self(child)
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A folder of one test, removed when it ends.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("oxrtc-tunnel-{name}-{}-{}", std::process::id(), free_port()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    /// Writes a file and gives its path.
    pub fn write(&self, name: &str, text: &str) -> String {
        let path = self.0.join(name);
        std::fs::write(&path, text).unwrap();
        path.display().to_string()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A MediaMTX with RTSP over TCP alone, on a free port, with the paths given.
pub struct MediaMtx {
    _process: Process,
    _dir: TempDir,
    pub port: u16,
}

impl MediaMtx {
    pub fn start(paths: &str) -> Self {
        let binary = PathBuf::from(std::env::var("OXRTC_MEDIAMTX").expect("OXRTC_MEDIAMTX"));
        let port = free_port();
        let off = ["api", "metrics", "pprof", "playback", "rtmp", "hls", "webrtc", "srt", "moq"]
            .map(|protocol| format!("{protocol}: no\n"))
            .concat();
        let config = format!("{off}rtspTransports: [tcp]\nrtspAddress: 127.0.0.1:{port}\npaths:\n{paths}");
        let dir = TempDir::new("mediamtx");
        let file = dir.write("mediamtx.yml", &config);
        let process = Process::start(&binary, &[&file]);
        Self { _process: process, _dir: dir, port }
    }

    /// A connection to its RTSP port, once it listens.
    pub fn connect(&self) -> TcpStream {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            match TcpStream::connect(("127.0.0.1", self.port)) {
                Ok(stream) => return timed(stream),
                Err(error) => assert!(Instant::now() < deadline, "MediaMTX does not listen: {error}"),
            }
            pause();
        }
    }
}
