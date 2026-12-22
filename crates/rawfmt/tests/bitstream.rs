//! The H.264 and H.265 byte-stream reader on what FFmpeg 8 really writes: the
//! pictures it reads are the ones ffprobe counts, the keyframes the ones it
//! flags, what is served again decodes with `-xerror`, a stream joined mid-way
//! starts at its next keyframe, and a pump on a TCP socket FFmpeg serves gives
//! them whole. Skipped when FFmpeg is absent (a failure where OXRTC_NO_SKIP is set).
#![allow(dead_code, missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

#[path = "../../rtsp-server/tests/common/tools.rs"]
mod tools;

mod common;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use common::{Factory, new_hub};
use oxrtc_core::frame::validate_avcc;
use oxrtc_core::{Event, SourceError};
use oxrtc_rawfmt::{Format, Pump, PumpSpec, ReaderOptions, Registry, Unit};
use tools::{ffmpeg, ffprobe, run};

const VIDEO: &str = "testsrc2=size=320x240:rate=25";

struct Recipe {
    name: &'static str,
    format: Format,
    args: Vec<&'static str>,
}

fn x264(extra: &[&'static str]) -> Vec<&'static str> {
    let mut args = vec!["-c:v", "libx264", "-pix_fmt", "yuv420p", "-g", "25", "-bf", "0", "-f", "h264"];
    args.extend_from_slice(extra);
    args
}

fn recipes() -> Vec<Recipe> {
    let r = |name, format, args| Recipe { name, format, args };
    vec![
        r("x264", Format::H264, x264(&[])),
        r("x264 with delimiters", Format::H264, x264(&["-x264-params", "aud=1"])),
        r("x264 B-frames", Format::H264, x264(&["-bf", "3", "-g", "50"])),
        r(
            "x264 interlaced (MBAFF)",
            Format::H264,
            x264(&["-flags", "+ildct+ilme", "-x264opts", "tff=1:fake-interlaced=0"]),
        ),
        r(
            "x264 SEI and filler heavy",
            Format::H264,
            x264(&["-x264-params", "nal-hrd=cbr:pic-struct=1:bitrate=800:vbv-maxrate=800:vbv-bufsize=800:aud=1"]),
        ),
        r("x264 several slices", Format::H264, x264(&["-x264-params", "slices=4"])),
        r(
            "x265",
            Format::H265,
            vec!["-c:v", "libx265", "-x265-params", "log-level=error", "-pix_fmt", "yuv420p", "-f", "hevc"],
        ),
        r(
            "x265 with delimiters and B-frames",
            Format::H265,
            vec![
                "-c:v",
                "libx265",
                "-x265-params",
                "log-level=error:aud=1:bframes=4:keyint=40",
                "-pix_fmt",
                "yuv420p",
                "-f",
                "hevc",
            ],
        ),
    ]
}

async fn make(dir: &Path, ffmpeg: &Path, name: &str, input: &str, args: &[&str], seconds: &str) -> Vec<u8> {
    let path = dir.join(format!("{}.bin", name.replace([' ', '(', ')'], "_")));
    let target = path.to_str().unwrap().to_owned();
    let mut all = vec!["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", input];
    all.extend_from_slice(args);
    all.extend_from_slice(&["-t", seconds, "-y", &target]);
    let (ok, _, err) = run(ffmpeg, &all, Duration::from_secs(300)).await;
    assert!(ok, "ffmpeg could not make {name}: {err}");
    std::fs::read(&path).unwrap()
}

/// (packets, keyframes) as ffprobe counts them in a raw file.
async fn probe(ffprobe: &Path, file: &Path, format: &Format) -> (usize, usize) {
    let (ok, out, err) = run(
        ffprobe,
        &[
            "-v",
            "error",
            "-f",
            format.name(),
            "-show_entries",
            "packet=flags",
            "-of",
            "csv=p=0",
            file.to_str().unwrap(),
        ],
        Duration::from_secs(120),
    )
    .await;
    assert!(ok, "ffprobe: {err}");
    let flags: Vec<&str> = out.lines().filter(|l| !l.trim().is_empty()).collect();
    (flags.len(), flags.iter().filter(|f| f.contains('K')).count())
}

fn read_all(format: &Format, bytes: &[u8], step: usize) -> Vec<Unit> {
    let mut reader = Registry::builtin().build(format, &ReaderOptions::default()).unwrap();
    let mut out = Vec::new();
    for piece in bytes.chunks(step) {
        reader.push(piece, &mut out).unwrap();
    }
    reader.finish(&mut out);
    out
}

struct Seen {
    frames: Vec<(i64, bool, bytes::Bytes)>,
    tracks: usize,
}

fn seen(units: Vec<Unit>) -> Seen {
    let mut seen = Seen { frames: Vec::new(), tracks: 0 };
    for unit in units {
        match unit {
            Unit::Frame(frame) => seen.frames.push((frame.pts, frame.keyframe, frame.data)),
            Unit::Tracks(_) => seen.tracks += 1,
            _ => {}
        }
    }
    seen
}

/// The frames as an Annex B file, as the stream would be served again.
fn annex_b(frames: &[(i64, bool, bytes::Bytes)]) -> Vec<u8> {
    let mut out = Vec::new();
    for (_, _, data) in frames {
        out.extend_from_slice(&oxrtc_core::frame::avcc_to_annex_b(data));
    }
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_pictures_read_are_the_pictures_ffprobe_counts_and_decode_without_error() {
    let (Some(ffmpeg), Some(ffprobe)) = (ffmpeg(), ffprobe()) else { return };
    let dir = tempfile::tempdir().unwrap();
    for recipe in recipes() {
        let bytes = make(dir.path(), &ffmpeg, recipe.name, VIDEO, &recipe.args, "2").await;
        let file = dir.path().join("probe.bin");
        std::fs::write(&file, &bytes).unwrap();
        let (packets, keys) = probe(&ffprobe, &file, &recipe.format).await;
        assert!(packets >= 40, "{}: {packets} packets", recipe.name);

        let whole = seen(read_all(&recipe.format, &bytes, bytes.len()));
        assert_eq!(whole.frames.len(), packets, "{}: frames", recipe.name);
        assert_eq!(whole.frames.iter().filter(|f| f.1).count(), keys, "{}: keyframes", recipe.name);
        assert_eq!(whole.tracks, 1, "{}: tracks announced once", recipe.name);
        for (_, _, data) in &whole.frames {
            assert!(validate_avcc(data).is_ok(), "{}", recipe.name);
        }
        // Any cut of the same bytes gives the same pictures.
        for step in [1_000, 65_536, 7] {
            let cut = seen(read_all(&recipe.format, &bytes, step));
            let strip = |s: &Seen| s.frames.iter().map(|f| (f.1, f.2.clone())).collect::<Vec<_>>();
            assert_eq!(strip(&cut), strip(&whole), "{}: cut every {step} bytes", recipe.name);
        }
        // The times are the VUI's 25 pictures a second, exactly.
        let times: Vec<i64> = whole.frames.iter().map(|f| f.0).collect();
        assert_eq!(times, (0..times.len() as i64).map(|n| n * 3600).collect::<Vec<_>>(), "{}", recipe.name);

        // Served again, FFmpeg decodes every picture with no error.
        let again = dir.path().join("again.bin");
        std::fs::write(&again, annex_b(&whole.frames)).unwrap();
        let (ok, _, err) = run(
            &ffmpeg,
            &[
                "-hide_banner",
                "-v",
                "error",
                "-xerror",
                "-f",
                recipe.format.name(),
                "-i",
                again.to_str().unwrap(),
                "-f",
                "null",
                "-",
            ],
            Duration::from_secs(120),
        )
        .await;
        assert!(ok, "{}: ffmpeg -xerror on the served stream: {err}", recipe.name);
        let (again_packets, again_keys) = probe(&ffprobe, &again, &recipe.format).await;
        assert_eq!((again_packets, again_keys), (packets, keys), "{}: served again", recipe.name);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_4k_stream_and_three_byte_start_codes_are_read_whole() {
    let (Some(ffmpeg), Some(ffprobe)) = (ffmpeg(), ffprobe()) else { return };
    let dir = tempfile::tempdir().unwrap();
    let bytes = make(
        dir.path(),
        &ffmpeg,
        "4k",
        "testsrc2=size=3840x2160:rate=10",
        &["-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p", "-g", "5", "-bf", "0", "-f", "h264"],
        "2",
    )
    .await;
    let file = dir.path().join("probe.bin");
    std::fs::write(&file, &bytes).unwrap();
    let (packets, keys) = probe(&ffprobe, &file, &Format::H264).await;
    let got = seen(read_all(&Format::H264, &bytes, 4096));
    assert_eq!((got.frames.len(), got.frames.iter().filter(|f| f.1).count()), (packets, keys));
    assert_eq!(packets, 20);
    // The same file with every four-byte start code made three bytes.
    let mut three = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at..].starts_with(&[0, 0, 0, 1]) {
            three.extend_from_slice(&[0, 0, 1]);
            at += 4;
        } else {
            three.push(bytes[at]);
            at += 1;
        }
    }
    let got3 = seen(read_all(&Format::H264, &three, 4096));
    assert_eq!(got3.frames.len(), packets);
    assert_eq!(
        got3.frames.iter().map(|f| f.2.clone()).collect::<Vec<_>>(),
        got.frames.iter().map(|f| f.2.clone()).collect::<Vec<_>>()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stream_joined_in_the_middle_of_a_gop_starts_at_its_next_keyframe() {
    let (Some(ffmpeg), Some(ffprobe)) = (ffmpeg(), ffprobe()) else { return };
    let dir = tempfile::tempdir().unwrap();
    let bytes = make(dir.path(), &ffmpeg, "joined", VIDEO, &x264(&["-x264-params", "aud=1"]), "2").await;
    let whole = seen(read_all(&Format::H264, &bytes, 4096));
    let keys: Vec<usize> = whole.frames.iter().enumerate().filter(|(_, f)| f.1).map(|(i, _)| i).collect();
    assert!(keys.len() >= 2);
    // Cut a third of the way into the first GOP: after the second picture's
    // delimiter, so the cut lands on a unit boundary and again inside a unit.
    let first_gop: usize = whole.frames[..keys[1]].iter().map(|f| f.2.len()).sum();
    let cut = first_gop / 3;
    let joined = seen(read_all(&Format::H264, &bytes[cut..], 1000));
    assert_eq!(joined.frames.len(), whole.frames.len() - keys[1]);
    assert!(joined.frames[0].1);
    assert_eq!(joined.frames[0].2, whole.frames[keys[1]].2);
    assert_eq!(joined.tracks, 1);
    let file = dir.path().join("joined.bin");
    std::fs::write(&file, &bytes[cut..]).unwrap();
    // FFmpeg's own count of what it can decode from the same bytes is not less.
    let (packets, _) = probe(&ffprobe, &file, &Format::H264).await;
    assert!(packets >= joined.frames.len());
}

async fn free_port() -> u16 {
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    socket.local_addr().unwrap().port()
}

/// A pump on a real TCP socket FFmpeg serves, reading the stream with the real
/// reader: what the hub's consumer receives.
async fn pumped(ffmpeg: &Path, args: &[&str], format: Format) -> (Vec<(i64, bool)>, Duration, Result<(), SourceError>) {
    let port = free_port().await;
    let url = format!("tcp://127.0.0.1:{port}?listen=1");
    let mut all = vec!["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", VIDEO];
    all.extend_from_slice(args);
    all.extend_from_slice(&["-t", "2", "-y", &url]);
    let mut child = tokio::process::Command::new(ffmpeg)
        .args(&all)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let waiting = tokio::time::Instant::now();
    let socket = loop {
        match tokio::net::TcpStream::connect(("127.0.0.1", port)).await {
            Ok(socket) => break socket,
            Err(_) if waiting.elapsed() < Duration::from_secs(60) => {
                tokio::time::sleep(Duration::from_millis(100)).await
            }
            Err(error) => panic!("FFmpeg never listened on {port}: {error}"),
        }
    };
    let pump = Pump::new(Arc::new(Registry::builtin()));
    let factory = Arc::new(Factory::default());
    let spec = PumpSpec { stall: Duration::from_secs(90), format: Some(format), ..PumpSpec::default() };
    let outcome = factory.add("cam", pump.clone(), spec, Box::new(socket));
    let hub = new_hub(factory);
    let started = tokio::time::Instant::now();
    let mut sub = common::subscribe(&hub, "cam").await;
    let mut got = Vec::new();
    let mut first = None;
    let result = loop {
        let ended = outcome.lock().unwrap().clone();
        if let Some(result) = ended {
            // What the hub still holds for the consumer.
            while let Ok(Ok(Event::Frame { frame, .. })) =
                tokio::time::timeout(Duration::from_millis(200), sub.recv()).await
            {
                got.push((frame.pts, frame.keyframe));
            }
            break result;
        }
        if let Ok(Ok(Event::Frame { frame, .. })) = tokio::time::timeout(Duration::from_millis(50), sub.recv()).await {
            first.get_or_insert(started.elapsed());
            got.push((frame.pts, frame.keyframe));
        }
    };
    let _ = child.wait().await;
    (got, first.unwrap_or_default(), result)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pump_on_a_socket_ffmpeg_serves_gives_every_picture_once_and_paces_a_file_at_its_own_speed() {
    let (Some(ffmpeg), Some(ffprobe)) = (ffmpeg(), ffprobe()) else { return };
    let dir = tempfile::tempdir().unwrap();
    for recipe in recipes().into_iter().filter(|r| matches!(r.name, "x264 with delimiters" | "x264 B-frames" | "x265"))
    {
        let bytes = make(dir.path(), &ffmpeg, recipe.name, VIDEO, &recipe.args, "2").await;
        let file = dir.path().join("probe.bin");
        std::fs::write(&file, &bytes).unwrap();
        let (packets, keys) = probe(&ffprobe, &file, &recipe.format).await;
        let started = tokio::time::Instant::now();
        let (got, first, result) = pumped(&ffmpeg, &recipe.args, recipe.format).await;
        let took = started.elapsed();
        assert_eq!(result, Err(SourceError::Ended), "{}", recipe.name);
        assert_eq!(got.len(), packets, "{}: every picture once", recipe.name);
        assert_eq!(got.iter().filter(|f| f.1).count(), keys, "{}", recipe.name);
        assert!(got.windows(2).all(|w| w[1].0 > w[0].0), "{}: times go forward", recipe.name);
        let span = got.last().unwrap().0 - got.first().unwrap().0;
        assert!((span - 3600 * (packets as i64 - 1)).abs() <= 3600, "{}: span {span}", recipe.name);
        // A two-second file played at its own speed: not in a flash. The
        // encoder's own time is in it, so the bound is loose.
        assert!(took >= Duration::from_millis(900), "{}: {took:?} for two seconds of video", recipe.name);
        eprintln!("{}: {} pictures, first after {first:?}, whole in {took:?}", recipe.name, got.len());
    }
}
