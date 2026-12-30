//! What the player's tests share: measuring a played sound, tones and WAVs,
//! an HTTP stand-in, and a look at the processes of this machine.
#![allow(dead_code, missing_docs)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use oxrtc_ffmpeg::{AudioPlayer, FfmpegConfig, InputPolicy, PlayError, PlayStream};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::time::Instant;

/// A sound played to its end (or its error), as measured.
#[derive(Debug)]
pub struct Played {
    pub pcm: Vec<u8>,
    pub frames: usize,
    /// When each frame arrived, from the moment [`drain`] began.
    pub arrivals: Vec<Duration>,
    pub error: Option<PlayError>,
}

impl Played {
    /// Seconds of sound at `rate`.
    pub fn seconds(&self, rate: u32) -> f64 {
        self.pcm.len() as f64 / 2.0 / f64::from(rate)
    }

    /// From the first frame to the last, in seconds.
    pub fn span(&self) -> f64 {
        match (self.arrivals.first(), self.arrivals.last()) {
            (Some(first), Some(last)) => (*last - *first).as_secs_f64(),
            _ => 0.0,
        }
    }

    pub fn samples(&self) -> Vec<i16> {
        let (pairs, _) = self.pcm.as_chunks::<2>();
        pairs.iter().map(|c| i16::from_le_bytes(*c)).collect()
    }
}

/// Reads `stream` to its end.
pub async fn drain(mut stream: PlayStream) -> Played {
    let start = Instant::now();
    let mut played = Played { pcm: Vec::new(), frames: 0, arrivals: Vec::new(), error: None };
    while let Some(item) = stream.next().await {
        match item {
            Ok(frame) => {
                played.frames += 1;
                played.arrivals.push(start.elapsed());
                played.pcm.extend_from_slice(&frame.pcm);
            }
            Err(error) => played.error = Some(error),
        }
    }
    played
}

/// How much of `pcm` (S16LE mono at `rate`) is a sine of `frequency`: 1 for a pure one, near 0
/// for noise or another pitch (Goertzel).
pub fn tone(pcm: &[i16], rate: u32, frequency: f64) -> f64 {
    let n = pcm.len() as f64;
    let w = 2.0 * std::f64::consts::PI * frequency / f64::from(rate);
    let (mut s1, mut s2) = (0.0f64, 0.0f64);
    let mut energy = 0.0f64;
    for &x in pcm {
        let x = f64::from(x);
        energy += x * x;
        let s0 = x + 2.0 * w.cos() * s1 - s2;
        s2 = s1;
        s1 = s0;
    }
    if energy == 0.0 {
        return 0.0;
    }
    let power = s1 * s1 + s2 * s2 - 2.0 * w.cos() * s1 * s2;
    2.0 * power / (n * energy)
}

/// A WAV of 16-bit PCM: a sine of `frequency` for `seconds`, the same in every channel.
pub fn wav(rate: u32, channels: u16, seconds: f64, frequency: f64) -> Vec<u8> {
    let frames = (f64::from(rate) * seconds) as usize;
    let mut data = Vec::with_capacity(frames * usize::from(channels) * 2);
    for i in 0..frames {
        let v = (f64::sin(2.0 * std::f64::consts::PI * frequency * i as f64 / f64::from(rate)) * 12_000.0) as i16;
        for _ in 0..channels {
            data.extend_from_slice(&v.to_le_bytes());
        }
    }
    wav_of(1, rate, channels, 16, &data)
}

/// A WAV of `data` coded as `format` (1 PCM, 6 A-law, 7 mu-law).
pub fn wav_of(format: u16, rate: u32, channels: u16, bits: u16, data: &[u8]) -> Vec<u8> {
    let align = channels * bits / 8;
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&format.to_le_bytes());
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * u32::from(align)).to_le_bytes());
    out.extend_from_slice(&align.to_le_bytes());
    out.extend_from_slice(&bits.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(data);
    out
}

/// `name` in `dir`, made by `ffmpeg` from a sine (`args` are its output options).
pub async fn encode(ffmpeg: &Path, dir: &Path, name: &str, seconds: u32, frequency: u32, args: &[&str]) -> PathBuf {
    let path = dir.join(name);
    let source = format!("sine=frequency={frequency}:sample_rate=44100:duration={seconds}");
    let mut all = vec!["-hide_banner", "-v", "error", "-y", "-f", "lavfi", "-i", source.as_str()];
    all.extend_from_slice(args);
    let out = path.to_str().unwrap().to_owned();
    all.push(&out);
    let (ok, _, err) = crate::common::run(ffmpeg, &all, Duration::from_secs(60)).await;
    assert!(ok, "ffmpeg {all:?}: {err}");
    path
}

pub fn policy(dir: &Path) -> InputPolicy {
    InputPolicy { media_dirs: vec![dir.to_owned()], ..InputPolicy::default() }
}

/// A player on `bin`, FFmpeg for every sound or the native WAV reader first.
pub fn player(bin: &Path, native: bool) -> AudioPlayer {
    AudioPlayer::new(&FfmpegConfig { bin: bin.to_owned(), native_audio: native, ..FfmpegConfig::default() })
}

/// What the stand-in answers on a path.
#[derive(Clone)]
pub struct Route {
    pub status: &'static str,
    pub content_type: &'static str,
    pub body: Body,
    /// Whether it takes `Range` requests (and says it does).
    pub ranges: bool,
}

#[derive(Clone)]
pub enum Body {
    Static(Vec<u8>),
    /// `header`, then `chunk` every `every` (no delay at 0), until the client goes or `stop_after`
    /// chunks have been sent (then silence, the connection held).
    Endless {
        header: Vec<u8>,
        chunk: Vec<u8>,
        every: Duration,
        stop_after: Option<usize>,
    },
    /// Accepts, then says nothing.
    Silent,
}

pub struct Stand {
    pub addr: std::net::SocketAddr,
    /// One line a request: `GET /path range=<value|none>`.
    pub requests: Arc<Mutex<Vec<String>>>,
    /// When the first connection came.
    pub first: Arc<Mutex<Option<Instant>>>,
}

impl Stand {
    pub fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.addr)
    }

    pub fn count(&self) -> usize {
        self.requests.lock().unwrap().len()
    }
}

/// An HTTP/1.0 server of `routes`, on a free port.
pub async fn stand(routes: Vec<(&str, Route)>) -> Stand {
    let routes: Arc<HashMap<String, Route>> = Arc::new(routes.into_iter().map(|(p, r)| (p.to_owned(), r)).collect());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let first = Arc::new(Mutex::new(None));
    let (seen, firsts) = (requests.clone(), first.clone());
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else { return };
            firsts.lock().unwrap().get_or_insert_with(Instant::now);
            let (routes, seen) = (routes.clone(), seen.clone());
            tokio::spawn(async move {
                let mut head = Vec::new();
                let mut buf = [0u8; 2048];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    match socket.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => head.extend_from_slice(&buf[..n]),
                    }
                    if head.len() > 16_384 {
                        return;
                    }
                }
                let text = String::from_utf8_lossy(&head).into_owned();
                let line = text.lines().next().unwrap_or_default().to_owned();
                let path = line.split(' ').nth(1).unwrap_or("/").split('?').next().unwrap_or("/").to_owned();
                let range =
                    text.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("range: bytes=").map(str::to_owned));
                let method = line.split(' ').next().unwrap_or_default().to_owned();
                seen.lock().unwrap().push(format!("{method} {path} range={}", range.clone().unwrap_or("none".into())));
                let Some(route) = routes.get(&path) else {
                    let _ = socket.write_all(b"HTTP/1.0 404 Not Found\r\nContent-Length: 0\r\n\r\n").await;
                    return;
                };
                match &route.body {
                    Body::Silent => {
                        tokio::time::sleep(Duration::from_secs(600)).await;
                    }
                    Body::Static(bytes) => {
                        let (status, slice, extra) = match (&range, route.ranges) {
                            (Some(r), true) => {
                                let (from, to) = r.split_once('-').unwrap_or(("0", ""));
                                let from: usize = from.parse().unwrap_or(0).min(bytes.len());
                                let to: usize = to.parse().map_or(bytes.len() - 1, |t: usize| t.min(bytes.len() - 1));
                                let to = to.max(from);
                                (
                                    "206 Partial Content",
                                    bytes.get(from..(to + 1).min(bytes.len())).unwrap_or_default(),
                                    format!("Content-Range: bytes {from}-{to}/{}\r\n", bytes.len()),
                                )
                            }
                            _ => (route.status, bytes.as_slice(), String::new()),
                        };
                        let accept = if route.ranges { "Accept-Ranges: bytes\r\n" } else { "" };
                        let head = format!(
                            "HTTP/1.0 {status}\r\nContent-Type: {}\r\nContent-Length: {}\r\n{accept}{extra}Connection: close\r\n\r\n",
                            route.content_type,
                            slice.len()
                        );
                        if method == "HEAD" {
                            let _ = socket.write_all(head.as_bytes()).await;
                            return;
                        }
                        let _ = socket.write_all(head.as_bytes()).await;
                        let _ = socket.write_all(slice).await;
                    }
                    Body::Endless { header, chunk, every, stop_after } => {
                        let head = format!(
                            "HTTP/1.0 {}\r\nContent-Type: {}\r\nConnection: close\r\n\r\n",
                            route.status, route.content_type
                        );
                        if socket.write_all(head.as_bytes()).await.is_err() || socket.write_all(header).await.is_err() {
                            return;
                        }
                        let mut sent = 0usize;
                        let begun = Instant::now();
                        loop {
                            if stop_after.is_some_and(|n| sent >= n) {
                                tokio::time::sleep(Duration::from_secs(600)).await;
                                return;
                            }
                            // On a schedule, not a sleep a chunk: a timer that rounds up (15.6 ms
                            // on Windows) would make the stand slower than the sound it sends.
                            if !every.is_zero() {
                                tokio::time::sleep_until(begun + *every * (sent as u32 + 1)).await;
                            }
                            if socket.write_all(chunk).await.is_err() {
                                return;
                            }
                            sent += 1;
                        }
                    }
                }
            });
        }
    });
    Stand { addr, requests, first }
}

pub fn route(content_type: &'static str, body: Body) -> Route {
    Route { status: "200 OK", content_type, body, ranges: false }
}

/// How many FFmpeg processes of this machine have `marker` in their command line.
pub async fn ffmpeg_running(marker: &str) -> usize {
    let marker = marker.to_owned();
    tokio::task::spawn_blocking(move || {
        if cfg!(windows) {
            let script = format!(
                "(Get-CimInstance Win32_Process | Where-Object {{ $_.Name -like 'ffmpeg*' -and $_.CommandLine -like '*{marker}*' }} | Measure-Object).Count"
            );
            let out = std::process::Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-Command", &script]).output().unwrap();
            String::from_utf8_lossy(&out.stdout).trim().parse().unwrap_or(0)
        } else {
            let out = std::process::Command::new("ps").args(["-eo", "comm,args"]).output().unwrap();
            String::from_utf8_lossy(&out.stdout).lines().filter(|l| l.starts_with("ffmpeg") && l.contains(&marker)).count()
        }
    })
    .await
    .unwrap()
}

/// A name no other test of this run uses.
pub fn unique(prefix: &str) -> String {
    // A counter, not the clock: two tests can read the clock in the same tick.
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let number = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("{prefix}{}x{number}", std::process::id())
}
