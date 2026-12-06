//! The sniffer and the pump on what FFmpeg 8 really writes: a file of every
//! format, every cut of its first 64 bytes, what FFmpeg writes that is not a
//! camera stream, and a pump on a TCP socket FFmpeg itself serves. Skipped
//! when FFmpeg is absent (a failure where OXRTC_NO_SKIP is set).
#![allow(dead_code, missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

#[path = "../../rtsp-server/tests/common/tools.rs"]
mod tools;

mod common;

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{Factory, Stub, new_hub, registry_for, subscribe};
use oxrtc_core::SourceError;
use oxrtc_rawfmt::{Format, Pump, PumpSpec, Sniff, identify, sniff, sniff_at_end};
use tools::{ffmpeg, run};

const VIDEO: &[&str] = &["-f", "lavfi", "-i", "testsrc2=size=320x240:rate=25"];
const SOUND: &[&str] = &["-f", "lavfi", "-i", "sine=frequency=440:sample_rate=44100"];

/// (name, inputs and encoders, container arguments, the file's extension)
fn recipes() -> Vec<(&'static str, Vec<&'static str>, Format)> {
    let both = [VIDEO, SOUND].concat();
    let x264 = ["-c:v", "libx264", "-g", "25", "-bf", "0", "-pix_fmt", "yuv420p"];
    let sound = [SOUND, &["-c:a", "aac"][..]].concat();
    vec![
        ("h264.h264", [VIDEO, &x264, &["-f", "h264"]].concat(), Format::H264),
        (
            "hevc.hevc",
            [VIDEO, &["-c:v", "libx265", "-x265-params", "log-level=error", "-pix_fmt", "yuv420p", "-f", "hevc"]]
                .concat(),
            Format::H265,
        ),
        ("mpegts.ts", [&both[..], &x264, &["-c:a", "aac", "-f", "mpegts"]].concat(), Format::MpegTs { stride: 188 }),
        (
            "m2ts.m2ts",
            [&both[..], &x264, &["-c:a", "aac", "-mpegts_m2ts_mode", "1", "-f", "mpegts"]].concat(),
            Format::MpegTs { stride: 192 },
        ),
        ("adts.aac", [&sound[..], &["-f", "adts"]].concat(), Format::Adts),
        ("wav.wav", [SOUND, &["-c:a", "pcm_s16le", "-f", "wav"]].concat(), Format::Wav),
        ("y4m.y4m", [VIDEO, &["-pix_fmt", "yuv420p", "-f", "yuv4mpegpipe"]].concat(), Format::Y4m),
        ("flv.flv", [&both[..], &x264, &["-c:a", "aac", "-f", "flv"]].concat(), Format::Flv),
        ("mjpeg.mjpeg", [VIDEO, &["-c:v", "mjpeg", "-f", "mjpeg"]].concat(), Format::Mjpeg),
        ("mpjpeg.mpjpeg", [VIDEO, &["-c:v", "mjpeg", "-f", "mpjpeg"]].concat(), Format::MultipartJpeg),
    ]
}

/// What FFmpeg writes that no camera sends.
fn others() -> Vec<(&'static str, Vec<&'static str>)> {
    let x264 = ["-c:v", "libx264", "-pix_fmt", "yuv420p"];
    vec![
        ("a.png", [VIDEO, &["-frames:v", "1"]].concat()),
        ("a.gif", [VIDEO, &["-frames:v", "5"]].concat()),
        ("a.mp4", [VIDEO, &x264].concat()),
        ("a.mkv", [VIDEO, &x264].concat()),
        ("a.avi", [VIDEO, &["-c:v", "mpeg4"]].concat()),
        ("a.mp3", [SOUND, &["-c:a", "libmp3lame"]].concat()),
        ("a.ogg", [SOUND, &["-c:a", "libopus"]].concat()),
        ("a.flac", [SOUND, &["-c:a", "flac"]].concat()),
    ]
}

async fn make(dir: &Path, ffmpeg: &Path, name: &str, args: &[&str]) -> Option<Vec<u8>> {
    let path = dir.join(name);
    let target = path.to_str().unwrap().to_owned();
    let mut all = vec!["-hide_banner", "-loglevel", "error"];
    all.extend_from_slice(args);
    all.extend_from_slice(&["-t", "2", "-y", &target]);
    let (ok, _, err) = run(ffmpeg, &all, Duration::from_secs(60)).await;
    if !ok {
        tools::skip(&format!("ffmpeg could not make {name}: {err}"));
        return None;
    }
    Some(std::fs::read(&path).unwrap())
}

#[tokio::test]
async fn every_real_file_is_told_and_every_cut_of_its_first_bytes_agrees() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let dir = tempfile::tempdir().unwrap();
    for (name, args, want) in recipes() {
        let data = make(dir.path(), &ffmpeg, name, &args).await.unwrap_or_else(|| panic!("{name} was not made"));
        let head = &data[..data.len().min(65_536)];
        assert_eq!(sniff(head), Sniff::Is(want, 0), "{name}: {} bytes", data.len());
        assert_eq!(sniff_at_end(&data[..data.len().min(65_536)]), Sniff::Is(want, 0), "{name}");
        let mut decided = false;
        for k in 0..=head.len().min(2_000) {
            match sniff(&head[..k]) {
                Sniff::NeedMore(n) => assert!(!decided && n > k, "{name}: NeedMore({n}) at {k}"),
                Sniff::Is(format, 0) => {
                    assert_eq!(format, want, "{name}: at {k}");
                    decided = true;
                }
                other => panic!("{name}: {other:?} at {k} bytes"),
            }
        }
        assert!(decided, "{name}: still undecided at 2000 bytes");
        // The first 64 bytes of it, one byte at a time, are never wrong.
        for k in 0..=64.min(head.len()) {
            assert!(!matches!(sniff(&head[..k]), Sniff::Not), "{name}: Not at {k}");
        }
    }
}

#[tokio::test]
async fn what_ffmpeg_writes_that_is_not_a_camera_stream_is_refused_and_named() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let dir = tempfile::tempdir().unwrap();
    let mut refused = 0;
    for (name, args) in others() {
        let Some(data) = make(dir.path(), &ffmpeg, name, &args).await else { continue };
        let head = &data[..data.len().min(65_536)];
        assert_eq!(sniff(head), Sniff::Not, "{name}");
        assert_eq!(sniff_at_end(head), Sniff::Not, "{name}");
        let known = identify(head).unwrap_or_else(|| panic!("{name}: no name"));
        assert!(known.media, "{name}: {known:?}");
        refused += 1;
    }
    assert!(refused >= 5, "only {refused} files were made");
}

async fn free_port() -> u16 {
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    socket.local_addr().unwrap().port()
}

/// A pump on a real TCP socket served by FFmpeg, sniffing, with a stub reader.
async fn pump_from_ffmpeg(args: &[&str], want: Format) -> (Vec<u8>, oxrtc_rawfmt::PumpStats, Result<(), SourceError>) {
    let ffmpeg = ffmpeg().unwrap();
    let port = free_port().await;
    let url = format!("tcp://127.0.0.1:{port}?listen=1");
    let mut all = vec!["-hide_banner", "-loglevel", "error"];
    all.extend_from_slice(args);
    all.extend_from_slice(&["-t", "2", "-y", &url]);
    let mut child = tokio::process::Command::new(&ffmpeg)
        .args(&all)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let waiting = tokio::time::Instant::now();
    let socket = loop {
        match tokio::net::TcpStream::connect(("127.0.0.1", port)).await {
            Ok(socket) => break socket,
            Err(_) if waiting.elapsed() < Duration::from_secs(20) => {
                tokio::time::sleep(Duration::from_millis(100)).await
            }
            Err(error) => panic!("FFmpeg never listened on {port}: {error}"),
        }
    };
    let collected = Arc::new(Mutex::new(Vec::new()));
    let make = {
        let collected = collected.clone();
        move || {
            let mut stub = Stub::new();
            stub.sink = Some(collected.clone());
            stub
        }
    };
    let pump = Pump::new(registry_for(
        &["h264", "h265", "hevc", "mpegts", "adts", "wav", "y4m", "flv", "mjpeg", "mpjpeg"],
        make,
    ));
    let factory = Arc::new(Factory::default());
    let spec = PumpSpec { stall: Duration::from_secs(20), ..PumpSpec::default() };
    let outcome = factory.add("cam", pump.clone(), spec, Box::new(socket));
    let hub = new_hub(factory);
    let mut sub = subscribe(&hub, "cam").await;
    let result = loop {
        if let Some(result) = outcome.lock().unwrap().clone() {
            break result;
        }
        let _ = tokio::time::timeout(Duration::from_millis(50), sub.recv()).await;
    };
    let _ = child.wait().await;
    let stats = pump.counters().stats();
    assert_eq!(stats.format, Some(want));
    let data = collected.lock().unwrap().clone();
    (data, stats, result)
}

/// Every format FFmpeg writes, over a socket it serves itself: the format told, every byte
/// counted once and handed to the reader from the first, the stream's end seen.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pump_on_a_real_tcp_socket_served_by_ffmpeg_reads_every_format_whole_and_once() {
    if ffmpeg().is_none() {
        return;
    }
    for (name, args, want) in recipes() {
        let (data, stats, result) = pump_from_ffmpeg(&args, want).await;
        assert_eq!(result, Err(SourceError::Ended), "{name}");
        assert!(data.len() > 1_000, "{name}: {} bytes", data.len());
        assert_eq!(stats.bytes as usize, data.len(), "{name}: every byte counted once, none lost");
        assert!(matches!(sniff(&data[..data.len().min(65_536)]), Sniff::Is(format, 0) if format == want), "{name}");
        assert!(stats.frames >= 1, "{name}");
    }
}
