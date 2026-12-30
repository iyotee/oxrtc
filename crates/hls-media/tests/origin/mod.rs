//! MediaMTX 1.21.3 and go2rtc 1.9.15 as HLS origins on free loopback ports,
//! and the little HTTP and playlist reading a test needs to take their
//! segments. Both processes are killed when their value is dropped.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use crate::common::tools;

struct Killed(Child);

impl Drop for Killed {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn spawn(program: &Path, args: &[&str], cwd: &Path) -> Killed {
    let mut command = Command::new(program);
    command.args(args).current_dir(cwd).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    Killed(command.spawn().unwrap())
}

fn binary(variable: &str) -> Option<PathBuf> {
    let found = std::env::var_os(variable).map(PathBuf::from).filter(|path| path.is_file());
    if found.is_none() {
        tools::skip(&format!("{variable} is not set to a program on this machine"));
    }
    found
}

fn free_port() -> u16 {
    TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port()
}

fn listens(port: u16) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(Instant::now() < deadline, "nothing listens on {port}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The status, head and body of one GET; `http://127.0.0.1:port/...` only.
fn once(url: &str) -> (u16, String, Vec<u8>) {
    let (host, path) = url.strip_prefix("http://").unwrap().split_once('/').unwrap();
    let mut stream = TcpStream::connect(host).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    // HTTP/1.0: the answer is not chunked and ends with the connection.
    write!(stream, "GET /{path} HTTP/1.0\r\nHost: {host}\r\nConnection: close\r\n\r\n").unwrap();
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).unwrap();
    let end = answer.windows(4).position(|w| w == b"\r\n\r\n").expect("no header end");
    let head = String::from_utf8_lossy(&answer[..end]).into_owned();
    let status = head[9..12].parse().unwrap();
    (status, head, answer.split_off(end + 4))
}

fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().filter_map(|l| l.split_once(':')).find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim())
}

/// One GET, following redirects. No cookie is sent back: MediaMTX then puts
/// its session in the query of every URI it lists.
fn request(url: &str) -> (u16, Vec<u8>) {
    let mut url = url.to_owned();
    for _ in 0..4 {
        let (status, head, body) = once(&url);
        let Some(location) = header(&head, "location").filter(|_| status == 302) else { return (status, body) };
        url = match location.strip_prefix('/') {
            Some(path) => format!("http://{}/{path}", url.split('/').nth(2).unwrap()),
            None if location.starts_with("http://") => location.to_owned(),
            None => join(&url, location),
        };
    }
    panic!("{url}: redirected for ever");
}

/// The body of a GET that must answer 200.
fn get(url: &str) -> Vec<u8> {
    let (status, body) = request(url);
    assert_eq!(status, 200, "{url}");
    body
}

/// Asks until `url` answers 200 with a body `wanted` accepts.
fn wait_for(url: &str, wanted: impl Fn(&str) -> bool) -> String {
    let deadline = Instant::now() + Duration::from_secs(40);
    loop {
        let (status, body) = request(url);
        let text = String::from_utf8_lossy(&body).into_owned();
        if status == 200 && wanted(&text) {
            return text;
        }
        assert!(Instant::now() < deadline, "{url}: {status} {text}");
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// `uri` of a playlist read at `base`.
fn join(base: &str, uri: &str) -> String {
    format!("{}/{uri}", base.rsplit_once('/').unwrap().0)
}

fn attribute<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    line.split_once(&format!("{name}=\""))?.1.split_once('"').map(|(value, _)| value)
}

fn uris(playlist: &str) -> impl Iterator<Item = &str> {
    playlist.lines().filter(|line| !line.is_empty() && !line.starts_with('#'))
}

struct Segment {
    uri: String,
    parts: Vec<String>,
}

/// A rendition with its bytes, fetched as soon as it was listed: an origin
/// keeps a segment a few seconds only.
pub struct Rendition {
    pub init: Vec<u8>,
    pub segments: Vec<Vec<u8>>,
    /// The parts of the segments that list them, by segment index.
    pub parts: Vec<(usize, Vec<Vec<u8>>)>,
}

fn fetch(playlist: &Playlist) -> Rendition {
    let segments = playlist.segments.iter().map(|s| get(&s.uri)).collect();
    let parts = playlist.segments.iter().enumerate().filter(|(_, s)| !s.parts.is_empty());
    let parts = parts.map(|(at, s)| (at, s.parts.iter().map(|uri| get(uri)).collect())).collect();
    Rendition { init: get(&playlist.map), segments, parts }
}

/// The init and the complete segments of a media playlist, gaps left out.
struct Playlist {
    map: String,
    segments: Vec<Segment>,
}

fn media_playlist(url: &str, text: &str) -> Playlist {
    let (mut map, mut segments, mut parts, mut gap) = (String::new(), Vec::new(), Vec::new(), false);
    for line in text.lines() {
        if line.starts_with("#EXT-X-MAP:") {
            map = join(url, attribute(line, "URI").unwrap());
        } else if line.starts_with("#EXT-X-PART:") {
            parts.push(join(url, attribute(line, "URI").unwrap()));
        } else if line == "#EXT-X-GAP" {
            gap = true;
        } else if !line.is_empty() && !line.starts_with('#') {
            let listed = std::mem::take(&mut parts);
            if !std::mem::take(&mut gap) && line != "gap.mp4" {
                segments.push(Segment { uri: join(url, line), parts: listed });
            }
        }
    }
    Playlist { map, segments }
}

/// MediaMTX serving Low-Latency HLS of a picture and a sound FFmpeg publishes.
pub struct MediaMtx {
    _server: Killed,
    _publisher: Killed,
    rtsp: u16,
    hls: u16,
}

impl MediaMtx {
    pub fn start(ffmpeg: &Path, cwd: &Path) -> Option<Self> {
        let mediamtx = binary("OXRTC_MEDIAMTX")?;
        let (rtsp, hls) = (free_port(), free_port());
        let off: String = ["api", "metrics", "pprof", "playback", "rtmp", "webrtc", "srt", "moq"]
            .map(|protocol| format!("{protocol}: no\n"))
            .concat();
        let config = format!(
            "{off}rtspTransports: [tcp]\nrtspAddress: 127.0.0.1:{rtsp}\nhls: yes\nhlsAddress: 127.0.0.1:{hls}\n\
             hlsVariant: lowLatency\nhlsSegmentCount: 7\nhlsSegmentDuration: 1s\nhlsPartDuration: 200ms\n\
             paths:\n  cam:\n"
        );
        std::fs::write(cwd.join("mediamtx.yml"), config).unwrap();
        let server = spawn(&mediamtx, &["mediamtx.yml"], cwd);
        listens(rtsp);
        let target = format!("rtsp://127.0.0.1:{rtsp}/cam");
        let mut args = vec!["-v", "error", "-re", "-f", "lavfi", "-i", "testsrc=size=320x240:rate=25"];
        args.extend(["-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000", "-pix_fmt", "yuv420p"]);
        args.extend(["-c:v", "libx264", "-preset", "ultrafast", "-g", "25", "-c:a", "aac", "-ac", "2"]);
        args.extend(["-f", "rtsp", "-rtsp_transport", "tcp", &target]);
        let publisher = spawn(ffmpeg, &args, cwd);
        Some(Self { _server: server, _publisher: publisher, rtsp, hls })
    }

    pub fn rtsp_url(&self) -> String {
        format!("rtsp://127.0.0.1:{}/cam", self.rtsp)
    }

    /// What the media playlists of the master list, each once it holds three
    /// segments.
    pub fn renditions(&self) -> Vec<Rendition> {
        listens(self.hls);
        let master_url = format!("http://127.0.0.1:{}/cam/index.m3u8", self.hls);
        let master = wait_for(&master_url, |text| text.contains("#EXT-X-STREAM-INF"));
        let renditions = master.lines().filter(|l| l.starts_with("#EXT-X-MEDIA:")).filter_map(|l| attribute(l, "URI"));
        let mut listed: Vec<String> = uris(&master).chain(renditions).map(|uri| join(&master_url, uri)).collect();
        listed.dedup();
        listed
            .iter()
            .map(|url| {
                let text = wait_for(url, |text| media_playlist(url, text).segments.len() >= 3);
                fetch(&media_playlist(url, &text))
            })
            .collect()
    }
}

/// go2rtc reading `source`, serving `stream.m3u8?mp4`.
pub struct Go2rtc {
    _server: Killed,
    api: u16,
}

impl Go2rtc {
    pub fn start(source: &str, cwd: &Path) -> Option<Self> {
        let go2rtc = binary("OXRTC_GO2RTC")?;
        let api = free_port();
        let config = format!(
            "api:\n  listen: \"127.0.0.1:{api}\"\nrtsp:\n  listen: \"\"\nwebrtc:\n  listen: \"\"\n\
             srtp:\n  listen: \"\"\nstreams:\n  cam: {source}\n"
        );
        std::fs::write(cwd.join("go2rtc.yaml"), config).unwrap();
        let server = spawn(&go2rtc, &["-config", "go2rtc.yaml"], cwd);
        listens(api);
        Some(Self { _server: server, api })
    }

    /// The init segment and the next `count` segments. A GET of go2rtc's
    /// segment takes what has gathered since the one before, so each listed
    /// number is asked once, in order.
    pub fn capture(&self, count: usize) -> (Vec<u8>, Vec<Vec<u8>>) {
        let master_url = format!("http://127.0.0.1:{}/api/stream.m3u8?src=cam&mp4", self.api);
        let master = wait_for(&master_url, |text| uris(text).next().is_some());
        let url = join(&master_url.replace("?src=cam&mp4", ""), uris(&master).next().unwrap());
        let text = wait_for(&url, |text| text.contains("#EXT-X-MAP:") && uris(text).next().is_some());
        let map = text.lines().find(|l| l.starts_with("#EXT-X-MAP:")).and_then(|l| attribute(l, "URI")).unwrap();
        let init = get(&join(&url, map));
        let (mut segments, mut last) = (Vec::new(), String::new());
        let deadline = Instant::now() + Duration::from_secs(30);
        while segments.len() < count {
            // The half second its playlist announces for a segment.
            std::thread::sleep(Duration::from_millis(500));
            assert!(Instant::now() < deadline, "go2rtc: {} segments", segments.len());
            let text = String::from_utf8(get(&url)).unwrap();
            if let Some(uri) = uris(&text).next().filter(|&uri| uri != last) {
                last = uri.to_owned();
                let body = get(&join(&url, uri));
                if !body.is_empty() {
                    segments.push(body);
                }
            }
        }
        (init, segments)
    }
}
