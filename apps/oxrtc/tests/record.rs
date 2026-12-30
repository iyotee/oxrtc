//! Recording to disk on the running server, the real path (F19W2): go2rtc
//! serves a camera that FFmpeg publishes (H.264 720p at 25 a second with a
//! keyframe each second, and AAC), oxrtc reads it in process and writes
//! fragmented MP4 segments of 10 s; then FFmpeg reads every file, and
//! MediaMTX 1.21.3's playback server, given the same directory, lists our
//! segments as one span and plays them.
//! Skipped (and passed) when FFmpeg or go2rtc is absent, and the MediaMTX half
//! when `OXRTC_MEDIAMTX` is. The same with `format: mpegts` (F19W3) and Opus:
//! each `.ts` file decodes alone, and put end to end they are one stream.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use common::*;
use oxrtc::App;
use oxrtc_api::config::parse;
use oxrtc_record::RecordEvent;
use tokio::process::Command;

const USER: &str = "admin";
const PASS: &str = "s3cret-api";
const ANY: &str = "127.0.0.1:0";
const NAME: &str = "%path/%Y-%m-%d_%H-%M-%S-%f_%z";

fn configuration(camera: &FakeCamera, root: &Path) -> String {
    let root = root.display().to_string().replace('\\', "/");
    format!(
        "api:\n  listen: \"{ANY}\"\n  username: \"{USER}\"\n  password: \"{PASS}\"\n\
         rtsp:\n  listen: \"{ANY}\"\nwebrtc:\n  listen: \"{ANY}\"\n  candidates: []\n\
         streams:\n  cam: \"{}\"\n\
         record:\n  enabled: true\n  path: \"{root}/{NAME}\"\n  segment_seconds: 10\n  part_ms: 500\n  streams: [cam]\n",
        camera.url("with_sound")
    )
}

fn segments_of(root: &Path) -> Vec<PathBuf> {
    files_of(root, "mp4")
}

fn files_of(root: &Path, extension: &str) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(root.join("cam"))
        .map(|dir| dir.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == extension)).collect())
        .unwrap_or_default();
    found.sort();
    found
}

/// What ffprobe says of a file: each packet's stream and decode time.
async fn packets(tools: &Tools, file: &Path) -> Vec<(u32, f64)> {
    let out = Command::new(&tools.ffprobe)
        .args(["-v", "error", "-show_entries", "packet=stream_index,dts_time", "-of", "csv=p=0"])
        .arg(file)
        .stdin(Stdio::null())
        .output()
        .await
        .unwrap();
    assert!(out.status.success(), "ffprobe failed on {}: {}", file.display(), String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| {
            // A transport stream's packets carry side data, listed after.
            let mut fields = line.split(',');
            let (stream, time) = (fields.next()?, fields.next()?);
            Some((stream.trim().parse().ok()?, time.trim().parse().ok()?))
        })
        .collect()
}

/// FFmpeg decodes the whole file and stops at the first error.
async fn decodes(tools: &Tools, file: &Path) -> bool {
    Command::new(&tools.ffmpeg)
        .args(["-v", "error", "-xerror", "-i"])
        .arg(file)
        .args(["-f", "null", "-"])
        .stdin(Stdio::null())
        .output()
        .await
        .is_ok_and(|out| out.status.success() && out.stderr.is_empty())
}

/// The wall time a file's name gives, as nanoseconds since 1970.
fn named(file: &Path) -> i128 {
    let stem = file.file_stem().unwrap().to_string_lossy().into_owned();
    // 2026-12-26_10-00-00-123456_+0100 (or _Z)
    let (date, rest) = stem.split_once('_').unwrap();
    let (time, zone) = rest.rsplit_once('_').unwrap();
    let (clock, micros) = time.rsplit_once('-').unwrap();
    let zone = if zone == "Z" { "Z".to_owned() } else { format!("{}:{}", &zone[..3], &zone[3..]) };
    let text = format!("{date}T{}.{micros}{zone}", clock.replace('-', ":"));
    text.parse::<jiff::Timestamp>().unwrap_or_else(|e| panic!("{text}: {e}")).as_nanosecond()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn segments_are_files_ffmpeg_decodes_and_mediamtx_plays() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    let _ = tracing_subscriber::fmt().with_max_level(tracing::Level::INFO).with_writer(std::io::stderr).try_init();
    let camera = FakeCamera::start_with_aac(&tools).await;
    let root = temp_dir("record");
    let app = App::start(&parse(&configuration(&camera, &root)).unwrap().0, None).await.unwrap();
    let api = app.addresses().api;
    let mut events = app.record_events().expect("record is enabled").subscribe();

    // Two segments complete in about 20 s; a third is open while it is listed.
    let mut complete = Vec::new();
    let mut listed = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    while complete.len() < 2 {
        let event = tokio::time::timeout_at(deadline, events.recv()).await.expect("two segments within 60 s").unwrap();
        if let RecordEvent::SegmentComplete { stream, path, duration, bytes } = event {
            assert_eq!(stream, "cam");
            eprintln!("complete: {} {duration:?} {bytes}", path.display());
            complete.push((path, duration, bytes));
        }
    }
    // While it records, the stream lists the recorder as one of its consumers.
    listed.push_str(&Request::new("GET", "/api/streams").auth(USER, PASS).send(api).await.text());
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(listed.contains("\"record\""), "no recorder among the consumers: {listed}");
    assert!(app.shutdown().await);

    let files = segments_of(&root);
    assert!(files.len() >= 3, "{files:?}");
    for (path, duration, bytes) in &complete {
        assert!(files.contains(path), "{} is not on the disk", path.display());
        assert_eq!(*bytes, std::fs::metadata(path).unwrap().len());
        assert!((9..=12).contains(&duration.as_secs()), "a segment of {duration:?}");
    }

    let mut previous: Option<(oxrtc_mp4::read::Init, i128)> = None;
    let mut total = 0u64;
    for file in &files {
        let bytes = std::fs::read(file).unwrap();
        let init = oxrtc_mp4::read::Init::parse(&bytes).unwrap();
        let mtxi = init.mtxi.expect("a segment of ours says what it is the next of");
        assert!(init.duration > 0, "{}: the header's duration was patched", file.display());
        total += init.duration;
        // The name says when the first sample was.
        let by_name = named(file);
        assert!(
            (by_name - i128::from(mtxi.wall_ns)).abs() < 10_000,
            "{} is named {by_name} ns, its header {}",
            file.display(),
            mtxi.wall_ns
        );
        if let Some((before, wall)) = &previous {
            let before = before.mtxi.unwrap();
            assert_eq!(mtxi.stream_id, before.stream_id, "one run");
            assert_eq!(mtxi.segment_number, before.segment_number + 1);
            // The next begins where the last ended: cut at a keyframe, nothing lost between.
            let gap = i128::from(mtxi.wall_ns) - wall;
            assert!(gap.abs() < 200_000_000, "{gap} ns between two segments");
        }
        previous = Some((init.clone(), i128::from(mtxi.wall_ns) + i128::from(init.duration) * 1_000_000));

        // FFmpeg reads it: decode times rise in each stream, and no step is a gap.
        let all = packets(&tools, file).await;
        assert!(all.len() > 100, "{} packets in {}", all.len(), file.display());
        for stream in 0..2 {
            let times: Vec<f64> = all.iter().filter(|p| p.0 == stream).map(|p| p.1).collect();
            assert!(times.len() > 20, "stream {stream} of {}: {} packets", file.display(), times.len());
            let worst = times.windows(2).map(|w| w[1] - w[0]).fold(f64::INFINITY, f64::min);
            assert!(worst > 0.0, "stream {stream} of {}: its decode times do not rise", file.display());
            assert!(times.windows(2).all(|w| w[1] - w[0] < 0.5), "a gap inside {}", file.display());
        }
        assert!(decodes(&tools, file).await, "FFmpeg could not decode {} to its end", file.display());
    }
    eprintln!("{} segments, {total} ms", files.len());

    mediamtx_plays(&tools, &root, total).await;
    camera.stop().await;
    remove_dir(&root).await;
}

/// MediaMTX's playback server, over the directory we wrote: one span, as long
/// as the segments together, that FFmpeg plays.
async fn mediamtx_plays(tools: &Tools, root: &Path, total_ms: u64) {
    let binary = PathBuf::from(
        std::env::var("OXRTC_MEDIAMTX")
            .unwrap_or_else(|_| "K:/LABS/CascadeProjects/bench-bin/mediamtx-v1.21.3/mediamtx.exe".to_owned()),
    );
    if !binary.is_file() {
        return skip(&format!("MediaMTX not found at {}", binary.display()));
    }
    let (port, dir) = (free_tcp_port(), temp_dir("mediamtx"));
    let slashes = root.display().to_string().replace('\\', "/");
    std::fs::write(
        dir.join("mediamtx.yml"),
        format!(
            "rtsp: false\nrtmp: false\nhls: false\nwebrtc: false\nsrt: false\nmoq: false\n\
             playback: true\nplaybackAddress: 127.0.0.1:{port}\n\
             paths:\n  cam: {{recordPath: '{slashes}/{NAME}', recordDeleteAfter: 0s}}\n"
        ),
    )
    .unwrap();
    let log = std::fs::File::create(dir.join("server.log")).unwrap();
    let mut server = Command::new(&binary)
        .arg(dir.join("mediamtx.yml"))
        .current_dir(&dir)
        .stdin(Stdio::null())
        .stdout(log.try_clone().unwrap())
        .stderr(log)
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let url = format!("http://127.0.0.1:{port}/list?path=cam");
    let mut listing = None;
    for _ in 0..100 {
        let out = Command::new("curl").args(["-s", "-m", "5", &url]).output().await;
        if let Some(out) = out.ok().filter(|o| o.status.success() && !o.stdout.is_empty()) {
            listing = Some(String::from_utf8_lossy(&out.stdout).into_owned());
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let listing = listing.unwrap_or_else(|| {
        panic!("MediaMTX did not answer: {}", std::fs::read_to_string(dir.join("server.log")).unwrap_or_default())
    });
    eprintln!("MediaMTX /list: {listing}");
    let spans: serde_json::Value = serde_json::from_str(&listing).unwrap();
    let spans = spans.as_array().unwrap();
    assert_eq!(spans.len(), 1, "our segments are one span to MediaMTX: {listing}");
    let span = &spans[0];
    let lasts = span["duration"].as_f64().unwrap();
    let total = total_ms as f64 / 1000.0;
    assert!((lasts - total).abs() < 1.0, "the span lasts {lasts} s, the segments {total} s");
    let played = dir.join("played.mp4");
    let got = Command::new("curl")
        .args(["-s", "-m", "60", "-o"])
        .arg(&played)
        .arg(span["url"].as_str().unwrap())
        .status()
        .await
        .unwrap();
    assert!(got.success());
    assert!(decodes(tools, &played).await, "FFmpeg cannot decode what MediaMTX plays");
    let seen = packets(tools, &played).await;
    assert!(seen.len() > 500, "{} packets in what MediaMTX plays", seen.len());
    let _ = server.kill().await;
    remove_dir(&dir).await;
}

/// Each stream's codec, as ffprobe names it.
async fn codecs(tools: &Tools, file: &Path) -> String {
    let out = Command::new(&tools.ffprobe)
        .args(["-v", "error", "-show_entries", "stream=codec_name", "-of", "csv=p=0"])
        .arg(file)
        .stdin(Stdio::null())
        .output()
        .await
        .unwrap();
    let mut names: Vec<&str> = std::str::from_utf8(&out.stdout).unwrap().split_whitespace().collect();
    names.sort_unstable();
    names.dedup();
    names.join("+")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mpegts_segments_decode_alone_and_are_one_stream_end_to_end() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    let camera = FakeCamera::start_with_opus(&tools).await;
    let root = temp_dir("record-ts");
    let text = configuration(&camera, &root).replace("segment_seconds: 10", "segment_seconds: 10\n  format: mpegts");
    let app = App::start(&parse(&text).unwrap().0, None).await.unwrap();
    let mut events = app.record_events().expect("record is enabled").subscribe();
    let mut complete = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    while complete.len() < 2 {
        let event = tokio::time::timeout_at(deadline, events.recv()).await.expect("two segments within 60 s").unwrap();
        if let RecordEvent::SegmentComplete { path, duration, bytes, .. } = event {
            eprintln!("complete: {} {duration:?} {bytes}", path.display());
            complete.push((path, duration, bytes));
        }
    }
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(app.shutdown().await);

    let files = files_of(&root, "ts");
    assert!(files.len() >= 3, "{files:?}");
    for (path, _, bytes) in &complete {
        assert!(files.contains(path), "{} is not on the disk", path.display());
        assert_eq!(*bytes, std::fs::metadata(path).unwrap().len());
    }
    let mut pictures = 0;
    for file in &files {
        let bytes = std::fs::read(file).unwrap();
        assert_eq!(bytes.len() % 188, 0, "{}: whole packets", file.display());
        assert_eq!(bytes[..3], [0x47, 0x40, 0x00], "{} starts with the tables", file.display());
        assert_eq!(codecs(&tools, file).await, "h264+opus");
        assert!(decodes(&tools, file).await, "FFmpeg could not decode {} alone", file.display());
        pictures += packets(&tools, file).await.iter().filter(|p| p.0 == 0).count();
    }

    // Put end to end (FFmpeg's concat protocol), one stream: every picture,
    // each 40 ms after the one before, across the cuts.
    let names: Vec<String> = files.iter().map(|f| f.display().to_string().replace('\\', "/")).collect();
    let joined = PathBuf::from(format!("concat:{}", names.join("|")));
    assert!(decodes(&tools, &joined).await, "FFmpeg could not decode the files put end to end");
    let all = packets(&tools, &joined).await;
    let video: Vec<f64> = all.iter().filter(|p| p.0 == 0).map(|p| p.1).collect();
    assert_eq!(video.len(), pictures);
    let steps: Vec<f64> = video.windows(2).map(|w| w[1] - w[0]).collect();
    let (least, most) = steps.iter().fold((f64::INFINITY, 0f64), |(a, b), &s| (a.min(s), b.max(s)));
    assert!(least > 0.02 && most < 0.06, "pictures from {least} to {most} s apart");
    // The completed segments' durations are what their pictures span.
    let told: f64 = complete.iter().map(|c| c.1.as_secs_f64()).sum();
    let first_two: usize = {
        let mut n = 0;
        for (path, ..) in &complete {
            n += packets(&tools, path).await.iter().filter(|p| p.0 == 0).count();
        }
        n
    };
    let spanned = first_two as f64 * 0.04;
    assert!((told - spanned).abs() < 0.2, "told {told} s, the pictures span {spanned} s");
    eprintln!("{} .ts segments, {pictures} pictures, {told:.3} s told for {spanned:.3} s", files.len());
    camera.stop().await;
    remove_dir(&root).await;
}

/// The server is killed (no shutdown, no handler: the process just ends) at
/// two instants of a recording: each file reads to its last whole part, and
/// what is lost is what the open part held.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_killed_server_leaves_files_that_read_to_their_last_part() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    let camera = FakeCamera::start_with_aac(&tools).await;
    let root = temp_dir("record-kill");
    let config = root.join("oxrtc.yaml");
    std::fs::write(&config, configuration(&camera, &root)).unwrap();
    let mut lost = Vec::new();
    for (round, seconds) in [4.3f64, 7.6].into_iter().enumerate() {
        let mut server = Oxrtc::start(&config);
        let began = std::time::Instant::now();
        // The segment's file is there once its first part is, a second in.
        let file = loop {
            if let Some(file) = segments_of(&root).into_iter().nth(round) {
                break file;
            }
            assert!(began.elapsed() < Duration::from_secs(40), "no segment within 40 s: {:?}", server.log());
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        let first = began.elapsed();
        tokio::time::sleep(Duration::from_secs_f64(seconds).saturating_sub(first)).await;
        let killed = std::time::SystemTime::now();
        server.child.kill().await.unwrap();
        let _ = server.child.wait().await;

        let bytes = std::fs::read(&file).unwrap();
        let init = oxrtc_mp4::read::Init::parse(&bytes).unwrap();
        assert_eq!(init.duration, 0, "a killed server could not patch the header");
        let summary = oxrtc_mp4::read::summarize(&bytes, &init).unwrap();
        assert!(summary.parts >= 5, "{} parts after {seconds} s", summary.parts);
        let wall = i128::from(init.mtxi.unwrap().wall_ns);
        let held = killed.duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() as i128 - wall;
        let missing = (held - i128::from(summary.duration_ns)) as f64 / 1e9;
        eprintln!(
            "killed after {held} ns: {} parts, {} ns on the disk, {missing:.3} s lost",
            summary.parts, summary.duration_ns
        );
        // The open part (500 ms) and a frame, with the scheduling of a busy machine.
        assert!((-0.2..1.5).contains(&missing), "{missing} s lost");
        lost.push(missing);
        // What is there is a file FFmpeg reads: every packet, to the last whole part.
        assert!(packets(&tools, &file).await.len() > 100);
        if summary.end == oxrtc_mp4::read::ScanEnd::Clean {
            assert!(decodes(&tools, &file).await, "FFmpeg could not decode {}", file.display());
        }
    }
    eprintln!("lost on a kill: {lost:?} s (part_ms 500)");
    camera.stop().await;
    remove_dir(&root).await;
}
