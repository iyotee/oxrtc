//! The HLS client against the bench's own origin (`bench/hls_src/origin.py`: Range, ETag and `304`, keep-alive,
//! a Digest rule, a cookie rule) serving what FFmpeg's `-f hls` wrote, on the real path. Skipped (a failure
//! under `OXRTC_NO_SKIP`) where FFmpeg or Python is not installed (`OXRTC_FFMPEG`, `OXRTC_PYTHON`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::Ordering;
use std::time::Duration;

use oxrtc_core::{SourceError, SourceSpec};
use oxrtc_http_client::{ByteRange, Client, ClientOptions, HttpClientConfig, HttpFactory, Kind, Request};
use url::Url;

fn ffmpeg() -> Option<PathBuf> {
    let path = std::env::var_os("OXRTC_FFMPEG").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("ffmpeg"));
    Command::new(&path)
        .arg("-version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .ok()?
        .success()
        .then_some(path)
}

/// Says why the test skips itself, and fails it where `OXRTC_NO_SKIP` is set (CI): a skipped test passes
/// and shows nothing.
fn skip(why: &str) {
    assert!(std::env::var_os("OXRTC_NO_SKIP").is_none(), "{why}: a skip is a failure where OXRTC_NO_SKIP is set");
    eprintln!("SKIP: {why}");
}

/// A Python that runs: `OXRTC_PYTHON`, else `python` and `python3` of the `PATH`.
fn python() -> Option<String> {
    let candidates = std::env::var("OXRTC_PYTHON").into_iter().chain(["python".to_owned(), "python3".to_owned()]);
    candidates.into_iter().find(|candidate| {
        Command::new(candidate)
            .args(["-c", "print(6 * 7)"])
            .output()
            .is_ok_and(|o| o.status.success() && o.stdout.starts_with(b"42"))
    })
}

struct Origin {
    child: Child,
    url: String,
}

impl Drop for Origin {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn start_origin(root: &Path) -> Option<Origin> {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/hls_origin.py");
    let mut child =
        Command::new(python()?).arg(script).arg(root).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let mut line = String::new();
    BufReader::new(child.stdout.take()?).read_line(&mut line).ok()?;
    let url = line.trim().trim_end_matches('/').to_owned();
    if !url.starts_with("http://") {
        let _ = child.kill();
        return None;
    }
    Some(Origin { child, url })
}

fn encode(ffmpeg: &Path, out: &Path, flags: &[&str]) {
    std::fs::create_dir_all(out).unwrap();
    let mut args: Vec<String> = [
        "-v",
        "error",
        "-y",
        "-f",
        "lavfi",
        "-i",
        "testsrc=size=320x240:rate=25",
        "-t",
        "7",
        "-c:v",
        "libx264",
        "-pix_fmt",
        "yuv420p",
        "-g",
        "50",
        "-f",
        "hls",
        "-hls_time",
        "2",
        "-hls_playlist_type",
        "vod",
    ]
    .map(str::to_owned)
    .to_vec();
    args.extend(flags.iter().map(|f| (*f).to_owned()));
    args.push(out.join("index.m3u8").display().to_string());
    assert!(Command::new(ffmpeg).args(&args).status().unwrap().success(), "ffmpeg {args:?}");
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
    }
}

fn client(source: &str) -> Client {
    let factory = HttpFactory::new(HttpClientConfig::default());
    factory.client(&SourceSpec::parse(source).unwrap(), ClientOptions::default(), None).unwrap()
}

#[tokio::test]
async fn reads_ffmpegs_hls_output_from_the_benchs_origin() {
    let Some(ffmpeg) = ffmpeg() else { return skip("no FFmpeg (set OXRTC_FFMPEG)") };
    let root = std::env::temp_dir().join(format!("oxrtc-hsen1-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    encode(&ffmpeg, &root.join("plain"), &[]);
    encode(&ffmpeg, &root.join("one"), &["-hls_flags", "single_file"]);
    copy_dir(&root.join("plain"), &root.join("private"));
    copy_dir(&root.join("plain"), &root.join("cookie"));
    let Some(origin) = start_origin(&root) else {
        return skip("no Python (set OXRTC_PYTHON) or the bench origin did not start");
    };
    let get = |c: &Client, path: &str, request: Request| {
        let (c, url) = (c.clone(), Url::parse(&format!("{}{path}", origin.url)).unwrap());
        async move { c.get(&url, &request).await }
    };

    // Playlist, 304 on the ETag, a whole segment: one connection (keep-alive), the origin's own Content-Type.
    let c = client(&format!("{}/", origin.url));
    let first = get(&c, "/plain/index.m3u8", Request::new(Kind::Playlist)).await.unwrap();
    let (etag, kind) = (first.head().etag.clone().expect("an ETag"), first.head().content_type.clone());
    assert_eq!(kind.as_deref(), Some("application/vnd.apple.mpegurl"));
    let playlist = String::from_utf8(first.bytes().await.unwrap().to_vec()).unwrap();
    assert!(playlist.starts_with("#EXTM3U") && playlist.contains("#EXT-X-ENDLIST"), "{playlist}");
    let mut again = Request::new(Kind::Playlist);
    again.if_none_match = Some(etag);
    assert!(get(&c, "/plain/index.m3u8", again).await.unwrap().is_not_modified());
    let on_disk = std::fs::read(root.join("plain/index0.ts")).unwrap();
    let segment = get(&c, "/plain/index0.ts", Request::new(Kind::Segment)).await.unwrap().bytes().await.unwrap();
    assert_eq!(segment.as_ref(), on_disk.as_slice(), "a whole segment arrives intact");
    assert_eq!(c.stats().connects.load(Ordering::Relaxed), 1, "keep-alive: one connection for three requests");

    // EXT-X-BYTERANGE: a part of the one file, answered 206, equal to the bytes on disk.
    let whole = std::fs::read(root.join("one/index.ts")).unwrap();
    let mut request = Request::new(Kind::Segment);
    request.range = Some(ByteRange { start: 188 * 10, len: Some(188 * 20) });
    let part = get(&c, "/one/index.ts", request).await.unwrap();
    assert_eq!(part.status(), 206);
    assert_eq!(part.bytes().await.unwrap().as_ref(), &whole[188 * 10..188 * 30]);
    let mut past = Request::new(Kind::Segment);
    past.range = Some(ByteRange { start: whole.len() as u64 + 10, len: Some(100) });
    assert!(matches!(get(&c, "/one/index.ts", past).await, Err(SourceError::Declined(_))), "416 is a refusal");

    // Digest: refused without the password, answered with it, and the answer kept for the next path.
    let bad = client(&format!("{}/", origin.url));
    assert!(matches!(get(&bad, "/private/index.m3u8", Request::new(Kind::Playlist)).await, Err(SourceError::Auth)));
    let good = client(&format!("{}/", origin.url.replace("http://", "http://u:p@")));
    for path in ["/private/index.m3u8", "/private/index0.ts"] {
        assert!(get(&good, path, Request::new(Kind::Playlist)).await.unwrap().bytes().await.is_ok(), "{path}");
    }
    assert_eq!(good.stats().connects.load(Ordering::Relaxed), 1, "the 401 body was drained: the connection lived");

    // A cookie set by the playlist comes back with the segment.
    let jar = client(&format!("{}/", origin.url));
    get(&jar, "/cookie/index.m3u8", Request::new(Kind::Playlist)).await.unwrap().bytes().await.unwrap();
    let segment = get(&jar, "/cookie/index0.ts", Request::new(Kind::Segment)).await.unwrap();
    assert_eq!(segment.bytes().await.unwrap().len(), std::fs::read(root.join("cookie/index0.ts")).unwrap().len());
    let log = std::fs::read_to_string(root.join("origin.log")).unwrap();
    let asked: Vec<&str> = log.lines().filter(|l| l.contains("\"/cookie/index0.ts\"")).collect();
    assert!(
        !asked.is_empty() && asked.iter().all(|l| l.contains("\"cookie\": \"sig=abc\"")),
        "the origin saw the cookie it set: {log}"
    );
    drop(origin);
    tokio::time::sleep(Duration::from_millis(50)).await;
    let _ = std::fs::remove_dir_all(&root);
}
