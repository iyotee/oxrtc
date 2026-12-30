//! The store's list against MediaMTX 1.21.3's own `/list`, on one tree made of
//! a segment MediaMTX wrote, its `mtxi` rewritten: thirty ranges, byte for
//! byte. Needs `OXRTC_MEDIAMTX` (or this machine's own copy); where
//! `OXRTC_NO_SKIP` is set, as in CI, its absence fails the test.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use oxrtc_mp4::read::Mp4Probe;
use oxrtc_playback::{WallTime, answer};
use oxrtc_recstore::{Container, Moment, PathTemplate, Store, StoreLimits, TimeZone};

/// 2026-10-01 11:00:00 UTC.
const BASE: u64 = 1_790_852_400;
/// The names are written one hour east, MediaMTX's own run included.
const OFFSET: i32 = 3600;

fn mediamtx() -> Option<PathBuf> {
    let path = std::env::var("OXRTC_MEDIAMTX")
        .unwrap_or_else(|_| "K:/LABS/CascadeProjects/bench-bin/mediamtx-v1.21.3/mediamtx.exe".to_owned());
    let path = PathBuf::from(path);
    if path.is_file() {
        return Some(path);
    }
    let why = format!("OXRTC_MEDIAMTX is not a file: {}", path.display());
    assert!(std::env::var_os("OXRTC_NO_SKIP").is_none(), "{why}: a skip is a failure where OXRTC_NO_SKIP is set");
    eprintln!("SKIP: {why}");
    None
}

/// A segment MediaMTX 1.21.3 recorded (H.264 and AAC, 4.273 s).
fn fixture() -> Vec<u8> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../recstore/tests/fixtures/rec/h264aac");
    let mut files: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).collect();
    files.sort();
    std::fs::read(&files[0]).unwrap()
}

fn find(data: &[u8], kind: &[u8; 4]) -> usize {
    data.windows(4).position(|w| w == kind).unwrap()
}

/// The fixture as segment `number` of run `run`, or with no `mtxi` for a run of
/// 0, its `mvhd` duration replaced where one is given.
fn segment(run: u8, number: u64, mvhd_ms: Option<u32>) -> Vec<u8> {
    let mut data = fixture();
    let mtxi = find(&data, b"mtxi");
    if run == 0 {
        data[mtxi..mtxi + 4].copy_from_slice(b"free");
    } else {
        data[mtxi + 8..mtxi + 24].fill(run);
        data[mtxi + 24..mtxi + 32].copy_from_slice(&number.to_be_bytes());
    }
    if let Some(ms) = mvhd_ms {
        let at = find(&data, b"mvhd") + 20;
        data[at..at + 4].copy_from_slice(&ms.to_be_bytes());
    }
    data
}

fn at(ms: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(BASE) + Duration::from_millis(ms)
}

fn template(root: &Path) -> PathTemplate {
    let text = format!("{}/rec/%path/%Y-%m-%d_%H-%M-%S-%f_%z", root.display().to_string().replace('\\', "/"));
    PathTemplate::parse(&text, Container::Fmp4).unwrap()
}

fn place(root: &Path, stream: &str, ms: u64, data: &[u8]) {
    let zone = TimeZone::posix("CET-1").unwrap();
    let path = template(root).encode(stream, at(ms), &zone).unwrap();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, data).unwrap();
}

fn store(root: &Path) -> Store {
    Store::new(vec![template(root)], TimeZone::UTC, Arc::new(Mp4Probe), StoreLimits::default())
}

/// Twelve segments: a run of five, a run with a number missing and a last file
/// still open (no duration in its header), then files with no `mtxi`, within
/// and past a second of one another, and one that overlaps.
fn tree(root: &Path) {
    const D: u64 = 4273;
    for n in 0..5 {
        place(root, "cam", n * D, &segment(1, n, None));
    }
    // 30 s: another run, its number 2 gone; the last one has no duration yet.
    place(root, "cam", 30_000, &segment(2, 0, None));
    place(root, "cam", 30_000 + D, &segment(2, 1, None));
    place(root, "cam", 30_000 + 3 * D, &segment(2, 3, Some(0)));
    // 60 s: no mtxi: 0.9 s after the end, then 1.1 s after, then 1 s before.
    place(root, "cam", 60_000, &segment(0, 0, None));
    place(root, "cam", 60_000 + D + 900, &segment(0, 0, None));
    place(root, "cam", 60_000 + 2 * D + 2000, &segment(0, 0, None));
    place(root, "cam", 60_000 + 3 * D + 1000, &segment(0, 0, None));
}

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// MediaMTX with its playback server alone, over `cam` in the tree of `dir`.
fn serve(binary: &Path, dir: &Path) -> (Server, u16) {
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let pattern = template(dir).root().display().to_string().replace('\\', "/");
    let config = format!(
        "rtsp: false\nrtmp: false\nhls: false\nwebrtc: false\nsrt: false\nmoq: false\n\
         playback: true\nplaybackAddress: 127.0.0.1:{port}\npaths:\n  cam: {{recordDeleteAfter: 0s, \
         recordPath: '{pattern}/%path/%Y-%m-%d_%H-%M-%S-%f_%z'}}\n"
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

/// The status and the body of a `GET`.
fn get(port: u16, target: &str) -> (u16, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    write!(stream, "GET {target} HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\n\r\n").unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    let status = answer.split_whitespace().nth(1).unwrap().parse().unwrap();
    (status, answer.split_once("\r\n\r\n").map_or_else(String::new, |(_, body)| body.to_owned()))
}

fn wall(time: SystemTime, offset_s: i32) -> WallTime {
    WallTime::from_system(time, offset_s).unwrap()
}

/// What oxrtc answers, as the playback routes write it.
fn ours(store: &Store, port: u16, start: Option<u64>, end: Option<u64>) -> (u16, String) {
    let start = start.map(|ms| Moment { time: at(ms), offset_s: OFFSET });
    let spans: Vec<_> = store
        .list("cam", start, end.map(at))
        .iter()
        .map(|s| oxrtc_playback::Span { start: wall(s.start.time, s.start.offset_s), duration: s.duration })
        .collect();
    if spans.is_empty() {
        return (404, answer::error_json("no recording segments found"));
    }
    (200, answer::list_json(&spans, &format!("http://127.0.0.1:{port}/get"), "cam"))
}

fn query(start: Option<u64>, end: Option<u64>) -> String {
    let mut query = String::from("/list?path=cam");
    for (name, ms) in [("start", start), ("end", end)] {
        if let Some(ms) = ms {
            let time = wall(at(ms), OFFSET).to_string();
            query.push_str(&format!("&{name}="));
            answer::query_escape(&time, &mut query);
        }
    }
    query
}

#[test]
fn the_list_is_mediamtx_own_for_thirty_ranges() {
    let Some(binary) = mediamtx() else { return };
    let dir = tempfile::tempdir().unwrap();
    tree(dir.path());
    let (_server, port) = serve(&binary, dir.path());
    let store = store(dir.path());

    let d = 4273;
    let ranges: [(Option<u64>, Option<u64>); 34] = [
        (None, None),
        (Some(0), None),
        (Some(2000), None),
        (None, Some(0)),
        (None, Some(2000)),
        (Some(2000), Some(5000)),
        (Some(d), None),
        (Some(5 * d), None),
        (Some(5 * d - 1), Some(30_000)),
        (Some(5 * d + 1), None),
        (Some(25_000), Some(29_999)),
        (Some(25_000), Some(31_000)),
        (Some(31_000), Some(31_000)),
        (None, Some(30_000)),
        (Some(30_000 + 2 * d), None),
        (Some(30_000 + 2 * d + 500), Some(30_000 + 3 * d + 500)),
        (Some(30_000 + 3 * d + 1000), None),
        (Some(44_000), Some(50_000)),
        (Some(59_000), None),
        (Some(60_000), Some(60_000 + d + 450)),
        (Some(60_000 + d + 450), None),
        (None, Some(60_000 + d + 899)),
        (Some(60_000 + 2 * d + 1500), None),
        (Some(60_000 + 3 * d + 1000), None),
        (Some(60_000 + 3 * d + 1500), Some(60_000 + 4 * d)),
        (Some(60_000 + 4 * d + 1000), None),
        (Some(60_000 + 4 * d + 1001), None),
        (Some(90_000), None),
        (Some(90_000), Some(95_000)),
        (Some(1), Some(1)),
        (Some(4000), Some(70_000)),
        (Some(20_000), Some(65_000)),
        (Some(29_000), None),
        (None, Some(100_000)),
    ];
    let mut compared = 0;
    for (start, end) in ranges {
        let theirs = get(port, &query(start, end));
        assert_eq!(ours(&store, port, start, end), theirs, "{start:?} {end:?}");
        compared += 1;
    }
    assert_eq!(compared, 34);
}

#[test]
fn a_broken_file_loses_itself_not_the_list() {
    let dir = tempfile::tempdir().unwrap();
    place(dir.path(), "cam", 0, &segment(1, 0, None));
    place(dir.path(), "cam", 2000, b"");
    let whole = segment(1, 1, Some(0));
    let header = find(&whole, b"moof") - 4;
    place(dir.path(), "cam", 4273, &whole[..header]);
    let torn = segment(1, 5, Some(0));
    place(dir.path(), "cam", 10_000, &torn[..torn.len() / 2]);
    place(dir.path(), "cam", 20_000, b"not a recording at all");
    let store = store(dir.path());

    let spans = store.list("cam", Some(Moment { time: at(3000), offset_s: 0 }), None);
    let ms: Vec<_> = spans.iter().map(|s| s.duration.as_millis()).collect();
    // What is left of the first, and the complete parts of the torn one
    // (MediaMTX also counts the part whose media is cut: 3.057 s).
    assert_eq!(ms, [1273, 2033]);
    assert_eq!(store.segments("cam").iter().filter(|s| s.header.is_some()).count(), 2);
}

/// The numbers REC2 keeps: a list of 1000 segments, the headers not yet read
/// and then read. Run by hand, in release:
/// `cargo test --release -p oxrtc-mp4 --test store_mediamtx -- --ignored --nocapture`.
#[test]
#[ignore = "a measure, not a check"]
fn a_thousand_segments() {
    let dir = tempfile::tempdir().unwrap();
    for n in 0..1000 {
        place(dir.path(), "cam", n * 4273, &segment(1, n, None));
    }
    let took = |what: &mut dyn FnMut() -> usize| {
        let from = Instant::now();
        let spans = what();
        (spans, from.elapsed())
    };
    let store = store(dir.path());
    let (spans, cold) = took(&mut || store.list("cam", None, None).len());
    let (_, warm) = took(&mut || store.list("cam", None, None).len());
    assert_eq!(spans, 1);
    let mut warm_all: Vec<_> = (0..9).map(|_| took(&mut || store.list("cam", None, None).len()).1).collect();
    warm_all.sort();
    println!("oxrtc cold {cold:?}, warm {warm:?}, warm median of 9 {:?}", warm_all[4]);
    if let Some(binary) = mediamtx() {
        let (_server, port) = serve(&binary, dir.path());
        let mut theirs: Vec<_> = (0..9).map(|_| took(&mut || get(port, "/list?path=cam").1.len()).1).collect();
        println!("MediaMTX first {:?}", theirs[0]);
        theirs.sort();
        println!("MediaMTX median of 9 {:?}", theirs[4]);
    }
}
