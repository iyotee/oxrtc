//! A server for looking at the recordings page in a browser before the store
//! and the fMP4 `get` are wired (F19B3): the real API router and the real web
//! interface on a real listener, over a stand-in catalog whose recordings are
//! cut out of ONE real file by a REAL FFmpeg, so that a browser decodes real
//! media and a cut at a time is a real cut.
//! `scripts/recordings_page_proof.mjs` drives it from headless Edge.
//!
//! `cargo run -p oxrtc-api --example recordings_page_stand_in -- <token> <ffmpeg> <source.mp4>`
//! prints `listening 127.0.0.1:<port>` and `epoch <unix ms>`, and serves until
//! its input closes. The source is 150 s of H.264 with a keyframe a second.
//! Streams: `porch` (recording now: 0 to 50 s of the file, a gap, 50 to 150 s
//! ending 20 s ago), a stream whose name holds markup (which a real store
//! never lists: the page shows it as text and the server's refusal as text),
//! `yard/north.cam-1_b` (a name with a slash) and `barn` (a day ago).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic, clippy::print_stdout)]

use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use oxrtc_api::{ApiState, Auth};
use oxrtc_core::{BoxFuture, CancellationToken, Drivers, Hub, Limits};
use oxrtc_playback::{Catalog, CatalogError, Cut, FileSegment, Media, Range, Span, StreamSummary, WallTime};
use tokio::net::TcpListener;

/// The name that must stay text on the page.
const HOSTILE: &str = "<img src=x onerror=\"document.title='pwned'\"> & <b>bold</b>";

/// One recorded run: when it began on the wall, how long, where the media is in the source.
#[derive(Clone, Copy)]
struct Run {
    start_ms: i128,
    seconds: u64,
    offset: u64,
}

struct Shelf {
    streams: Vec<(String, bool, Vec<Run>)>,
    ffmpeg: String,
    source: String,
}

fn time(ms: i128) -> WallTime {
    WallTime::from_unix_nanos(ms * 1_000_000, 0).unwrap()
}

impl Run {
    fn end_ms(self) -> i128 {
        self.start_ms + i128::from(self.seconds) * 1000
    }
}

impl Shelf {
    fn runs(&self, stream: &str) -> Option<&Vec<Run>> {
        self.streams.iter().find(|(name, ..)| name == stream).map(|(.., runs)| runs)
    }
}

/// The body of a `get`: FFmpeg's output as it is written, 64 KiB at a time.
fn media(ffmpeg: &str, source: &str, offset: f64, seconds: f64) -> Media {
    let mut child = Command::new(ffmpeg)
        .args(["-v", "error", "-ss", &format!("{offset:.3}"), "-i", source, "-t", &format!("{seconds:.3}")])
        .args(["-c", "copy", "-movflags", "frag_keyframe+empty_moov+default_base_moof", "-f", "mp4", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut out = child.stdout.take().unwrap();
    let (tx, rx) = tokio::sync::mpsc::channel::<std::io::Result<Bytes>>(8);
    std::thread::spawn(move || {
        let mut chunk = vec![0u8; 64 * 1024];
        loop {
            match out.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    if tx.blocking_send(Ok(Bytes::copy_from_slice(&chunk[..n]))).is_err() {
                        // The browser went away: stop the encoder.
                        let _ = child.kill();
                        break;
                    }
                }
                Err(error) => {
                    let _ = tx.blocking_send(Err(error));
                    break;
                }
            }
        }
        let _ = child.wait();
    });
    let body = futures_util::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|item| (item, rx)) });
    Media { content_type: "video/mp4", body: Box::pin(body) }
}

impl Catalog for Shelf {
    fn knows<'a>(&'a self, stream: &'a str) -> BoxFuture<'a, bool> {
        let known = self.runs(stream).is_some();
        Box::pin(async move { known })
    }

    fn list<'a>(&'a self, stream: &'a str, range: Range) -> BoxFuture<'a, Result<Vec<Span>, CatalogError>> {
        let spans: Vec<Span> = self
            .runs(stream)
            .into_iter()
            .flatten()
            .filter(|run| {
                range.start.is_none_or(|from| time(run.end_ms()) > from)
                    && range.end.is_none_or(|to| time(run.start_ms) < to)
            })
            .map(|run| Span { start: time(run.start_ms), duration: Duration::from_secs(run.seconds) })
            .collect();
        Box::pin(async move { if spans.is_empty() { Err(CatalogError::NoSegments) } else { Ok(spans) } })
    }

    fn streams(&self) -> BoxFuture<'_, Result<Vec<StreamSummary>, CatalogError>> {
        let all = self
            .streams
            .iter()
            .map(|(name, recording, runs)| StreamSummary {
                name: name.clone(),
                recording: *recording,
                bytes: runs.iter().map(|r| r.seconds * 250_000).sum(),
                segments: runs.len(),
                first: runs.first().map(|r| time(r.start_ms)),
                last: runs.last().map(|r| time(r.end_ms())),
            })
            .collect();
        Box::pin(async move { Ok(all) })
    }

    fn segments<'a>(&'a self, stream: &'a str) -> BoxFuture<'a, Result<Vec<FileSegment>, CatalogError>> {
        let files = self
            .runs(stream)
            .into_iter()
            .flatten()
            .map(|r| FileSegment { start: time(r.start_ms), duration: Some(Duration::from_secs(r.seconds)) })
            .collect();
        Box::pin(async move { Ok(files) })
    }

    fn get<'a>(&'a self, stream: &'a str, cut: &'a Cut) -> BoxFuture<'a, Result<Media, CatalogError>> {
        let start_ms = cut.start.unix_nanos() / 1_000_000;
        let found =
            self.runs(stream).into_iter().flatten().find(|r| r.start_ms <= start_ms && start_ms < r.end_ms()).copied();
        let result = match found {
            None => Err(CatalogError::NoSegments),
            Some(run) => {
                let offset = run.offset as f64 + (start_ms - run.start_ms) as f64 / 1000.0;
                let room = (run.end_ms() - start_ms) as f64 / 1000.0;
                let seconds = (cut.duration_ns as f64 / 1e9).min(room);
                Ok(media(&self.ffmpeg, &self.source, offset, seconds))
            }
        };
        Box::pin(async move { result })
    }
}

#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    let token = args.next().expect("a token");
    let ffmpeg = args.next().expect("the ffmpeg executable");
    let source = args.next().expect("the source file");
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as i128;
    let run = |ago: i128, seconds: u64, offset: u64| Run { start_ms: now - ago * 1000, seconds, offset };
    let shelf = Shelf {
        streams: vec![
            ("porch".into(), true, vec![run(300, 50, 0), run(120, 100, 50)]),
            (HOSTILE.into(), false, vec![run(900, 40, 0)]),
            ("barn".into(), false, vec![run(86_400 + 3600, 40, 100)]),
            ("yard/north.cam-1_b".into(), false, vec![run(600, 30, 20)]),
        ],
        ffmpeg,
        source,
    };
    let hub = Hub::new(Drivers::new(), Limits::default());
    let state = ApiState::new(hub, "stand-in", Auth::Credentials { basic: None, bearer: Some(token) })
        .with_recordings(Arc::new(shelf));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    println!("listening {}", listener.local_addr().unwrap());
    println!("epoch {now}");
    let cancel = CancellationToken::new();
    let stop = cancel.clone();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
        stop.cancel();
    });
    oxrtc_api::serve(listener, oxrtc_api::router(state), cancel).await.unwrap();
}
