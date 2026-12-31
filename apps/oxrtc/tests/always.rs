//! `always_available:` on the running server, the real path (F24P2): go2rtc
//! serves a camera that FFmpeg publishes (H.264 720p and A-law sound), oxrtc in
//! process reads it, and FFmpeg reads oxrtc over RTSP and over `stream.mp4`
//! with `-xerror`, the way a recorder or Home Assistant does. The camera is
//! taken away twice; the readers must never reconnect, must decode every
//! picture, and must see the camera again when it returns.
//! Skipped (and passed) when FFmpeg or go2rtc is absent.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use common::*;
use oxrtc::App;
use oxrtc_api::config::parse;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

const USER: &str = "admin";
const PASS: &str = "s3cret-api";
const ANY: &str = "127.0.0.1:0";
/// `quiet_ms` of the outage test: the silence after which the camera is away.
/// Long enough for a camera that stalls while the whole workspace is tested: at 2 s one
/// such stall showed a slate before the first outage.
const QUIET: Duration = Duration::from_millis(4000);
/// What a loaded machine may add to a step of presentation time, in seconds.
const SLACK: f64 = 0.5;
/// The longest step anywhere else: the camera's own first pictures through go2rtc have
/// shown 0.48 s.
const INSIDE: f64 = 1.0;

/// A picture as FFmpeg's `showinfo` filter prints it.
#[derive(Debug, Clone, Copy)]
struct Picture {
    /// Seconds since the reader started, when the line arrived.
    arrived: f64,
    /// The picture's presentation time, in seconds.
    pts: f64,
    /// The luma's standard deviation: a camera's test card is busy, a slate is
    /// a flat colour and some letters.
    stdev: f64,
    /// The picture's width.
    width: u32,
    height: u32,
}

impl Picture {
    fn slate(&self) -> bool {
        self.stdev < SLATE_STDEV
    }
}

/// Below this luma deviation a picture is a slate: the test card measures
/// about 60, the default slate (`#202020` with `#e0e0e0` letters) under 25.
const SLATE_STDEV: f64 = 30.0;

/// What a reader has shown so far, for the test that decides when the camera
/// goes away: pictures of the camera and of a slate.
#[derive(Default)]
struct Shown {
    camera: AtomicUsize,
    slate: AtomicUsize,
}

impl Shown {
    fn camera(&self) -> usize {
        self.camera.load(Ordering::SeqCst)
    }

    fn slate(&self) -> usize {
        self.slate.load(Ordering::SeqCst)
    }
}

/// Waits (up to a minute) until `done` holds.
async fn until(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !done() {
        assert!(Instant::now() < deadline, "{what}: not within 60 s");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// What one FFmpeg reader saw.
struct Seen {
    pictures: Vec<Picture>,
    /// Presentation times of the sound, seconds.
    sound: Vec<f64>,
    ok: bool,
    errors: Vec<String>,
}

fn field(line: &str, key: &str) -> Option<f64> {
    let rest = line.split(key).nth(1)?;
    rest.trim_start().split(|c: char| c.is_whitespace() || c == ']').next()?.parse().ok()
}

fn stdev_y(line: &str) -> Option<f64> {
    let rest = line.split("stdev:[").nth(1)?;
    rest.split_whitespace().next()?.parse().ok()
}

fn size(line: &str) -> Option<(u32, u32)> {
    let rest = line.split(" s:").nth(1)?;
    let (w, h) = rest.split_whitespace().next()?.split_once('x')?;
    Some((w.parse().ok()?, h.parse().ok()?))
}

/// Writes `frame:N pts:N pts_time:S` on standard output for every sound frame, each as it is
/// decoded (`print` says nothing of a frame with no metadata: `add` gives it some).
const SOUND_TIMES: &str = "ametadata=mode=add:key=seen:value=1,ametadata=mode=print:file=-:direct=1";

/// `ffmpeg -xerror` reading `url` for `seconds` of its time, every decoded
/// picture and sound frame listed with its time of arrival. The pictures are
/// read in FFmpeg's log (`showinfo`), the sound on its standard output: with
/// `ashowinfo` in the same log, the two filters' threads cut into each other's
/// lines, and a sound frame read the time of a picture ("the sound's times went
/// back" on CI; FFmpeg alone does it, with no oxrtc).
async fn read(
    tools: &Tools,
    url: &str,
    input: &[&str],
    seconds: u32,
    shown: Arc<Shown>,
    stop: Arc<tokio::sync::Notify>,
) -> Seen {
    let mut child = Command::new(&tools.ffmpeg)
        .args(["-hide_banner", "-nostats", "-loglevel", "info", "-xerror"])
        .args(input)
        .args(["-t", &seconds.to_string(), "-i", url])
        .args(["-map", "0:v", "-vf", "showinfo", "-f", "null", "-"])
        .args(["-map", "0:a?", "-af", SOUND_TIMES, "-f", "null", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let started = Instant::now();
    // `q` on its input ends FFmpeg the way a user does: what it decoded is flushed and it exits 0.
    let mut input_pipe = child.stdin.take().unwrap();
    tokio::spawn(async move {
        stop.notified().await;
        let _ = input_pipe.write_all(b"q").await;
        let _ = input_pipe.flush().await;
        // Keep the pipe open until FFmpeg is gone.
        tokio::time::sleep(Duration::from_secs(30)).await;
    });
    let mut times = BufReader::new(child.stdout.take().unwrap()).lines();
    let sound = tokio::spawn(async move {
        let mut sound = Vec::new();
        while let Some(line) = times.next_line().await.unwrap() {
            sound.extend(field(&line, "pts_time:"));
        }
        sound
    });
    let mut lines = BufReader::new(child.stderr.take().unwrap()).lines();
    let mut seen = Seen { pictures: Vec::new(), sound: Vec::new(), ok: false, errors: Vec::new() };
    while let Some(line) = lines.next_line().await.unwrap() {
        if line.contains("Parsed_showinfo") {
            if let (Some(pts), Some(stdev), Some((width, height))) =
                (field(&line, "pts_time:"), stdev_y(&line), size(&line))
            {
                let picture = Picture { arrived: started.elapsed().as_secs_f64(), pts, stdev, width, height };
                let counter = if picture.slate() { &shown.slate } else { &shown.camera };
                counter.fetch_add(1, Ordering::SeqCst);
                seen.pictures.push(picture);
            }
        } else if line.contains("rror") || line.contains("corrupt") || line.contains("Invalid") {
            eprintln!(
                "READER {} {:.2}s: {line}",
                url.rsplit('/').next().unwrap_or(""),
                started.elapsed().as_secs_f64()
            );
            seen.errors.push(line);
        }
    }
    seen.sound = sound.await.unwrap();
    seen.ok = child.wait().await.unwrap().success();
    seen
}

/// A stretch of pictures of one kind.
#[derive(Debug)]
struct Run {
    slate: bool,
    from: f64,
    to: f64,
    count: usize,
}

fn runs(pictures: &[Picture]) -> Vec<Run> {
    let mut out: Vec<Run> = Vec::new();
    for picture in pictures {
        match out.last_mut() {
            Some(run) if run.slate == picture.slate() => {
                run.to = picture.arrived;
                run.count += 1;
            }
            _ => out.push(Run { slate: picture.slate(), from: picture.arrived, to: picture.arrived, count: 1 }),
        }
    }
    out
}

fn timeline(name: &str, seen: &Seen) -> String {
    let mut text =
        format!("{name}: {} pictures, {} sound frames, ok={}\n", seen.pictures.len(), seen.sound.len(), seen.ok);
    for w in seen.pictures.windows(2) {
        if w[1].pts - w[0].pts > 0.25 {
            text += &format!(
                "  STEP {:.2}s at pts {:.2} (arrived {:.2}), {} -> {}\n",
                w[1].pts - w[0].pts,
                w[1].pts,
                w[1].arrived,
                w[0].slate(),
                w[1].slate()
            );
        }
    }
    for w in seen.sound.windows(2).filter(|w| w[1] < w[0]) {
        text += &format!("  SOUND BACK {:.3}s, {:.3} -> {:.3}\n", w[0] - w[1], w[0], w[1]);
    }
    for run in runs(&seen.pictures) {
        text += &format!(
            "  {:>5} {:6.2}s..{:6.2}s  {} pictures\n",
            if run.slate { "slate" } else { "camera" },
            run.from,
            run.to,
            run.count
        );
    }
    let widest = seen.pictures.iter().map(|p| (p.width, p.height)).max();
    text += &format!("  largest picture {widest:?}\n");
    text
}

fn configuration(camera: &FakeCamera, always: &str) -> String {
    format!(
        "api:\n  listen: \"{ANY}\"\n  username: \"{USER}\"\n  password: \"{PASS}\"\n\
         rtsp:\n  listen: \"{ANY}\"\nwebrtc:\n  listen: \"{ANY}\"\n  candidates: []\n\
         streams:\n  cam: \"{}\"\n{always}",
        camera.url("with_sound")
    )
}

/// What the readers saw while the camera went away twice.
struct Outcome {
    rtsp: Seen,
    /// A reader started in the middle of the second outage: its first
    /// picture's arrival is what a viewer of a dead camera waits.
    joined: Seen,
    /// A picture asked for with no FFmpeg between: `GET /api/frame.mp4` in the
    /// middle of the second outage, its status and how long it took.
    frame: (u16, Duration),
}

/// The camera goes away when the RTSP reader has had `warm` seconds of it (the
/// source's rhythm is learned by then), for `away` seconds, twice; each time
/// the readers must have the camera's pictures again before the next step.
async fn the_camera_goes_away_twice(
    mut camera: FakeCamera,
    tools: &Tools,
    rtsp: String,
    api: std::net::SocketAddr,
) -> Outcome {
    let (shown_rtsp, shown_joined) = (Arc::new(Shown::default()), Arc::new(Shown::default()));
    let stop = Arc::new(tokio::sync::Notify::new());
    let spawn = |url: String, input: &'static [&'static str], shown: Arc<Shown>| {
        let (tools, stop) = (tools.clone(), stop.clone());
        tokio::spawn(async move { read(&tools, &url, input, 600, shown, stop).await })
    };
    let rtsp_reader =
        spawn(rtsp.clone(), &["-rtsp_transport", "tcp", "-analyzeduration", "1000000"], shown_rtsp.clone());
    let started = Instant::now();
    let mut joined = None;
    let mut frame = (0, Duration::ZERO);
    until("the camera's first pictures", || shown_rtsp.camera() >= 25 * 14).await;
    for outage in 0..2 {
        let before = shown_rtsp.slate();
        camera.go_away().await;
        eprintln!("camera away at {:.2}", started.elapsed().as_secs_f64());
        // The slate shows (the stream's source is declared away after `quiet_ms`).
        until("the slate on RTSP", || shown_rtsp.slate() >= before + 25).await;
        eprintln!("slate on RTSP at {:.2}", started.elapsed().as_secs_f64());
        if outage == 1 {
            let (tools, url, shown, stop) =
                (tools.clone(), rtsp.clone(), shown_joined.clone(), Arc::new(tokio::sync::Notify::new()));
            let ends = stop.clone();
            let task = tokio::spawn(async move {
                read(&tools, &url, &["-rtsp_transport", "tcp", "-analyzeduration", "1000000"], 600, shown, stop).await
            });
            joined = Some((task, ends));
            let asked = Instant::now();
            let reply = Request::new("GET", "/api/frame.mp4?src=cam").auth(USER, PASS).send(api).await;
            frame = (reply.status, asked.elapsed());
        }
        tokio::time::sleep(Duration::from_secs(6)).await;
        let cam = shown_rtsp.camera();
        camera.come_back(tools).await;
        eprintln!("camera back at {:.2}", started.elapsed().as_secs_f64());
        until("the camera on RTSP again", || shown_rtsp.camera() >= cam + 50).await;
        eprintln!("camera seen again at {:.2}", started.elapsed().as_secs_f64());
        tokio::time::sleep(Duration::from_secs(4)).await;
    }
    if let Some((_, ends)) = &joined {
        ends.notify_one();
    }
    stop.notify_waiters();
    let outcome = Outcome { rtsp: rtsp_reader.await.unwrap(), joined: joined.unwrap().0.await.unwrap(), frame };
    camera.stop().await;
    outcome
}

/// Both sides of the timeline hold: a step in presentation time over `limit`
/// seconds is a stall a viewer sees.
fn steps(times: impl Iterator<Item = f64>) -> (f64, bool) {
    let times: Vec<f64> = times.collect();
    let longest = times.windows(2).map(|w| w[1] - w[0]).fold(0.0, f64::max);
    (longest, times.windows(2).all(|w| w[1] >= w[0]))
}

async fn start(tools: &Tools, always: &str) -> (FakeCamera, App, String) {
    let _ = tracing_subscriber::fmt().with_max_level(tracing::Level::INFO).with_writer(std::io::stderr).try_init();
    let camera = FakeCamera::start_with_sound(tools).await;
    let app = App::start(&parse(&configuration(&camera, always)).unwrap().0, None).await.unwrap();
    let rtsp = format!("rtsp://{}/cam", app.addresses().rtsp);
    (camera, app, rtsp)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_reader_across_two_outages_of_the_camera_never_reconnects() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    let (camera, app, rtsp) = start(
        &tools,
        &format!("always_available:\n  streams: [cam]\n  quiet_ms: {}\n  connect_ms: 10000\n", QUIET.as_millis()),
    )
    .await;

    let Outcome { rtsp: seen, joined, frame } =
        the_camera_goes_away_twice(camera, &tools, rtsp, app.addresses().api).await;
    eprintln!("{}{}", timeline("rtsp", &seen), timeline("joined", &joined));

    // One FFmpeg, one connection, from the first picture to the end: `-xerror` found nothing to stop for.
    assert!(seen.ok, "the reader ended with an error: {:?}", seen.errors);
    assert!(seen.errors.is_empty(), "{:?}", seen.errors);
    // The camera, a slate, the camera, a slate, the camera.
    let kinds: Vec<bool> = runs(&seen.pictures).iter().map(|run| run.slate).collect();
    assert_eq!(kinds, [false, true, false, true, false], "{}", timeline("rtsp", &seen));
    for run in runs(&seen.pictures).iter().filter(|run| run.slate) {
        assert!(run.count >= 25, "a slate of {} pictures for an outage of 6 s or more", run.count);
    }
    // The slate has the camera's size, and nothing else is ever shown.
    assert!(seen.pictures.iter().all(|p| (p.width, p.height) == (1280, 720)));
    // Presentation times only rise, in the picture and in the sound. The one step a reader
    // sees is where the camera falls silent: the slate starts after `quiet_ms` of silence, so
    // its first picture is dated that long after the camera's last one (never less: a bound of
    // exactly `quiet_ms` failed on CI with 2.00 s). Everywhere else, the return to the camera
    // included, the pictures follow one another.
    let switch = QUIET.as_secs_f64() + SLACK;
    let (longest, rising) = steps(seen.pictures.iter().map(|p| p.pts));
    assert!(rising, "the pictures' times went back");
    assert!(longest < switch, "a step of {longest:.2} s between two pictures");
    for pair in seen.pictures.windows(2) {
        let limit = if !pair[0].slate() && pair[1].slate() { switch } else { INSIDE };
        let step = pair[1].pts - pair[0].pts;
        assert!(
            step < limit,
            "a step of {step:.2} s at pts {:.2}, {} -> {}",
            pair[1].pts,
            pair[0].slate(),
            pair[1].slate()
        );
    }
    let (longest, rising) = steps(seen.sound.iter().copied());
    assert!(rising, "the sound's times went back");
    assert!(longest < switch, "a step of {longest:.2} s between two sound frames: the slate is silent, not absent");

    // A viewer that arrives while the camera is away is shown the slate, not a refusal.
    assert!(joined.ok, "{:?}", joined.errors);
    let first = joined.pictures.first().expect("a picture for a viewer of a camera that is away");
    assert!(first.slate(), "the first picture is the slate's");
    assert!(first.arrived < 8.0, "the first picture came after {:.1} s", first.arrived);
    // Without a player's own start-up in the way: the server's answer.
    eprintln!("frame.mp4 of a camera that is away: {} in {:?}", frame.0, frame.1);
    assert_eq!(frame.0, 200, "a picture, not a refusal");
    assert!(frame.1 < Duration::from_millis(1500), "the picture took {:?}", frame.1);
    assert!(app.shutdown().await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn without_the_section_the_picture_freezes_as_before() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    let (mut camera, app, rtsp) = start(&tools, "").await;
    let (shown, stop) = (Arc::new(Shown::default()), Arc::new(tokio::sync::Notify::new()));
    let reader = {
        let (tools, shown, stop) = (tools.clone(), shown.clone(), stop.clone());
        tokio::spawn(async move {
            read(&tools, &rtsp, &["-rtsp_transport", "tcp", "-analyzeduration", "1000000"], 600, shown, stop).await
        })
    };
    until("the camera's pictures", || shown.camera() >= 100).await;
    // The operator's maintenance slate needs no section: it works on any stream.
    let api = app.addresses().api;
    let reply = Request::new("POST", "/api/slate?src=cam").auth(USER, PASS).send(api).await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    until("the maintenance slate", || shown.slate() >= 25).await;
    let reply = Request::new("DELETE", "/api/slate?src=cam").auth(USER, PASS).send(api).await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    let lifted = shown.camera();
    until("the camera after the maintenance slate", || shown.camera() >= lifted + 100).await;
    let maintenance = shown.slate();
    camera.go_away().await;
    tokio::time::sleep(Duration::from_secs(8)).await;
    let frozen_at = shown.camera();
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(shown.camera(), frozen_at, "pictures still came");
    assert_eq!(shown.slate(), maintenance, "no slate for an outage without the section");
    stop.notify_waiters();
    let seen = reader.await.unwrap();
    assert!(seen.ok, "{:?}", seen.errors);
    camera.stop().await;
    assert!(app.shutdown().await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hold_keeps_the_camera_connected_with_no_reader() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    let (camera, app, _) = start(&tools, "always_available:\n  streams:\n    cam: {hold: true}\n").await;
    let api = app.addresses().api;
    tokio::time::sleep(Duration::from_secs(4)).await;
    let reply = Request::new("GET", "/api/streams?src=cam").auth(USER, PASS).send(api).await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    let listing = reply.json();
    let held = listing["consumers"].as_array().unwrap().iter().any(|c| c["format_name"] == "preload");
    assert!(held, "no reader and no hold in the listing: {listing}");
    assert_eq!(listing["sources"][0]["state"], "running", "{listing}");
    assert!(listing["producers"][0]["bytes_recv"].as_u64().unwrap() > 0, "the camera is read: {listing}");
    // Removed and made again through the API: the hold is the name's, not the object's.
    let listed = |reply: &Reply| {
        reply.status == 200
            && reply.json()["consumers"].as_array().is_some_and(|all| all.iter().any(|c| c["format_name"] == "preload"))
    };
    let reply = Request::new("DELETE", "/api/streams?src=cam").auth(USER, PASS).send(api).await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    let add = format!("/api/streams?name=cam&src={}", camera.url("with_sound"));
    let reply = Request::new("PUT", &add).auth(USER, PASS).send(api).await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    let asked = Instant::now();
    loop {
        let reply = Request::new("GET", "/api/streams?src=cam").auth(USER, PASS).send(api).await;
        if listed(&reply) {
            break;
        }
        assert!(asked.elapsed() < Duration::from_secs(10), "the stream made again is not held: {}", reply.text());
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    camera.stop().await;
    assert!(app.shutdown().await);
}
