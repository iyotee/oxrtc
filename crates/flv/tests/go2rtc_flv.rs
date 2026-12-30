//! The reference server as the producer: go2rtc 1.9.15 serves a stream on
//! `/api/stream.flv`, and what the demuxer reads of those bytes is held against
//! ffprobe's reading of the same bytes. Skipped when a program is absent (a
//! failure where OXRTC_NO_SKIP is set).
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;
#[path = "../../rtsp-server/tests/common/tools.rs"]
mod tools;

use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use bytes::Bytes;
use common::{packets, read, same_as_ffprobe};
use oxrtc_core::Codec;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tools::{ffmpeg, ffprobe, run, skip};

fn go2rtc() -> Option<PathBuf> {
    let path = std::env::var("OXRTC_GO2RTC")
        .unwrap_or_else(|_| "K:/LABS/CascadeProjects/bench-bin/go2rtc-1.9.15/go2rtc.exe".to_owned());
    let path = PathBuf::from(path);
    if path.is_file() {
        return Some(path);
    }
    skip(&format!("{} not found (set OXRTC_GO2RTC)", path.display()));
    None
}

/// The length of `file` cut after its last whole tag.
fn whole_tags(file: &[u8]) -> usize {
    let mut end = u32::from_be_bytes(file[5..9].try_into().unwrap()) as usize + 4;
    while let Some(header) = file.get(end..end + 11) {
        let size = u32::from_be_bytes([0, header[1], header[2], header[3]]) as usize;
        let next = end + 11 + size + 4;
        if next > file.len() {
            break;
        }
        end = next;
    }
    end
}

/// go2rtc listens before its modules have registered their routes: waits until
/// `/api/stream.flv` answers for itself.
async fn wait_for_the_route(port: u16) {
    for _ in 0..200 {
        if let Ok(mut socket) = TcpStream::connect(("127.0.0.1", port)).await {
            let ask = format!("GET /api/stream.flv?src=nope HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\n\r\n");
            let mut answer = String::new();
            if socket.write_all(ask.as_bytes()).await.is_ok()
                && socket.read_to_string(&mut answer).await.is_ok()
                && answer.contains("stream not found")
            {
                return;
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("go2rtc does not serve /api/stream.flv");
}

/// The body of `/api/stream.flv?src=cam`, read for `time`.
async fn stream_flv(port: u16, time: Duration) -> Vec<u8> {
    let mut socket = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    // HTTP/1.0: no chunked framing around the FLV.
    let request = format!("GET /api/stream.flv?src=cam HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\n\r\n");
    socket.write_all(request.as_bytes()).await.unwrap();
    let mut answer = Vec::new();
    let until = tokio::time::Instant::now() + time;
    let mut chunk = vec![0; 16 * 1024];
    while let Ok(Ok(count)) = tokio::time::timeout_at(until, socket.read(&mut chunk)).await {
        if count == 0 {
            break;
        }
        answer.extend_from_slice(&chunk[..count]);
    }
    let body = answer.windows(4).position(|w| w == b"\r\n\r\n").expect("no HTTP answer") + 4;
    let said = String::from_utf8_lossy(&answer[..body]).into_owned();
    assert!(said.starts_with("HTTP/1.0 200"), "{said}");
    answer.split_off(body)
}

#[tokio::test(flavor = "multi_thread")]
async fn the_stream_flv_of_go2rtc_reads_as_ffprobe_reads_it() {
    let (Some(go2rtc), Some(ffmpeg), Some(ffprobe)) = (go2rtc(), ffmpeg(), ffprobe()) else { return };
    let dir = tempfile::tempdir().unwrap();
    let clip = dir.path().join("camera.flv").to_string_lossy().replace('\\', "/");
    let (ok, _, err) = run(
        &ffmpeg,
        &[
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x240:rate=25",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=16000",
            "-c:v",
            "libx264",
            "-g",
            "25",
            "-bf",
            "0",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-t",
            "10",
            &clip,
        ],
        Duration::from_secs(60),
    )
    .await;
    assert!(ok, "ffmpeg failed: {err}");

    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let ffmpeg_path = ffmpeg.to_string_lossy().replace('\\', "/");
    let config = format!(
        "api:\n  listen: \"127.0.0.1:{port}\"\nrtsp:\n  listen: \"\"\nwebrtc:\n  listen: \"\"\nsrtp:\n  listen: \"\"\nstreams:\n  cam: \"exec:{ffmpeg_path} -v error -re -stream_loop -1 -i {clip} -c copy -f flv -\"\n"
    );
    let file = dir.path().join("go2rtc.yaml");
    std::fs::write(&file, config).unwrap();
    let log = std::fs::File::create(dir.path().join("go2rtc.log")).unwrap();
    let _server = tokio::process::Command::new(&go2rtc)
        .arg("-config")
        .arg(&file)
        .current_dir(dir.path())
        .stdin(Stdio::null())
        .stdout(log.try_clone().unwrap())
        .stderr(log)
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    wait_for_the_route(port).await;
    // go2rtc gives its source a few seconds to start and then answers with
    // nothing ("streams: unknown error"), which a loaded machine can reach.
    let mut flv = Vec::new();
    for _ in 0..3 {
        flv = stream_flv(port, Duration::from_secs(8)).await;
        if flv.len() > 20_000 {
            break;
        }
    }
    let log = || std::fs::read_to_string(dir.path().join("go2rtc.log")).unwrap_or_default();
    assert!(flv.len() > 20_000, "go2rtc sent {} bytes: {}", flv.len(), log());
    flv.truncate(whole_tags(&flv));
    let saved = dir.path().join("served.flv").to_string_lossy().into_owned();
    std::fs::write(&saved, &flv).unwrap();

    let theirs = packets(&ffprobe, &saved).await;
    let ours = read(&Bytes::from(flv), 1400);
    let codecs: Vec<Codec> = ours.tracks.iter().map(|t| t.codec).collect();
    assert!(codecs.contains(&Codec::H264) && codecs.contains(&Codec::Aac), "{codecs:?}");
    assert!(ours.frames.len() > 50, "{} frames", ours.frames.len());
    same_as_ffprobe("go2rtc stream.flv", &ours, &theirs, false);
}
