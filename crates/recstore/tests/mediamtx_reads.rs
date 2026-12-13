//! The other direction: segments named by this crate, listed by MediaMTX
//! 1.21.3's playback server. Needs `OXRTC_MEDIAMTX` (or this machine's own
//! copy); where `OXRTC_NO_SKIP` is set, as in CI, its absence fails the test.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use oxrtc_recstore::{Container, PathTemplate, TimeZone};

fn mediamtx() -> Option<PathBuf> {
    let path = std::env::var("OXRTC_MEDIAMTX")
        .unwrap_or_else(|_| "K:/LABS/CascadeProjects/bench-bin/mediamtx-v1.21.3/mediamtx.exe".to_owned());
    let path = PathBuf::from(path);
    if path.is_file() {
        return Some(path);
    }
    let why = format!("OXRTC_MEDIAMTX is not a file: {}", path.display());
    assert!(std::env::var_os("OXRTC_NO_SKIP").is_none(), "{why}: a skip is a failure where OXRTC_NO_SKIP is set");
    eprintln!("skipped: {why}");
    None
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// MediaMTX with its playback server alone, over the paths given.
fn serve(binary: &Path, dir: &Path, paths: &str) -> (Server, u16) {
    let port = free_port();
    let config = format!(
        "rtsp: false\nrtmp: false\nhls: false\nwebrtc: false\nsrt: false\nmoq: false\n\
         playback: true\nplaybackAddress: 127.0.0.1:{port}\npaths:\n{paths}"
    );
    std::fs::write(dir.join("mediamtx.yml"), config).unwrap();
    let log = std::fs::File::create(dir.join("server.log")).unwrap();
    let child = Command::new(binary)
        .arg(dir.join("mediamtx.yml"))
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(log.try_clone().unwrap())
        .stderr(log)
        .spawn()
        .unwrap();
    let server = Server(child);
    for _ in 0..200 {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return (server, port);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("MediaMTX does not listen: {}", std::fs::read_to_string(dir.join("server.log")).unwrap_or_default());
}

fn get(port: u16, target: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    write!(stream, "GET {target} HTTP/1.0\r\nHost: 127.0.0.1\r\n\r\n").unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    answer
}

/// Every file under `dir`, for the message of a failure.
fn every_file(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    oxrtc_recstore::walk(dir, &[], Default::default(), &mut |path| files.push(path));
    files
}

/// A fixture segment copied to the path this crate gives `stream` at `start`.
fn place(template: &PathTemplate, stream: &str, start: SystemTime, zone: &TimeZone) {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/rec/h264aac");
    let segment = std::fs::read_dir(fixtures).unwrap().next().unwrap().unwrap().path();
    let path = template.encode(stream, start, zone).unwrap();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::copy(segment, path).unwrap();
}

#[test]
fn mediamtx_lists_the_segments_this_crate_names() {
    let Some(binary) = mediamtx() else { return };
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().display().to_string().replace('\\', "/");
    let dated = format!("{root}/rec/%path/%Y-%m-%d_%H-%M-%S-%f_%z");
    let seconds = format!("{root}/sec/%path_%s_%f");
    // 2026-12-01 11:23:52.298065 UTC; and a clock that was never set.
    let start = UNIX_EPOCH + Duration::new(1_796_124_232, 298_065_000);
    let early = UNIX_EPOCH + Duration::new(42, 123_456_000);
    let ahead = TimeZone::posix("IST-5:30").unwrap();

    let template = PathTemplate::parse(&dated, Container::Fmp4).unwrap();
    place(&template, "front-1.a", start, &ahead);
    place(&template, "utc", start, &TimeZone::UTC);
    let template = PathTemplate::parse(&seconds, Container::Fmp4).unwrap();
    place(&template, "board", early, &TimeZone::UTC);
    place(&template, "cam_1", start, &TimeZone::UTC);

    // `recordDeleteAfter: 0s`: MediaMTX's cleaner keeps 24 h by default and
    // deletes a segment dated 2026-12-01 as soon as it starts.
    let paths = format!(
        "  front-1.a: {{recordPath: '{dated}', recordDeleteAfter: 0s}}\n  utc: {{recordPath: '{dated}', recordDeleteAfter: 0s}}\n  \
         board: {{recordPath: '{seconds}', recordDeleteAfter: 0s}}\n  cam_1: {{recordPath: '{seconds}', recordDeleteAfter: 0s}}\n"
    );
    let (_server, port) = serve(&binary, dir.path(), &paths);
    // MediaMTX answers in the offset of the name, or in its own zone where the
    // name says seconds since 1970: the instant is asked of it either way.
    for (stream, want) in [
        ("front-1.a", "\"start\":\"2026-12-01T16:53:52.298065+05:30\""),
        ("utc", "\"start\":\"2026-12-01T11:23:52.298065Z\""),
        ("board", ".123456"),
        ("cam_1", ".298065"),
    ] {
        let answer = get(port, &format!("/list?path={stream}"));
        assert!(answer.starts_with("HTTP/1.0 200"), "{stream}: {answer}\n{:?}", every_file(dir.path()));
        assert!(answer.contains(want), "{stream}: {answer}");
        // One segment, whose duration it read.
        assert_eq!(answer.matches("\"duration\":").count(), 1, "{stream}: {answer}");
    }
    let board = get(port, "/list?path=board");
    assert!(board.contains("\"start\":\"1970-01-01T") && board.contains(":00:42.123456"), "{board}");
}
