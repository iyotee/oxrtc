//! `GET /api/stream.ts` on the running server, the real path (F14 TSOUT2):
//! go2rtc and FFmpeg as the camera (H.264 and AAC), oxrtc in process, and
//! FFmpeg's own HTTP client reading the URL a user gives ffplay or VLC. FFmpeg
//! reads it with `-v warning` and says nothing, `ffprobe` finds both tracks, a
//! reader that joins in the middle of the stream (a cut at an offset that is
//! no packet's) gets the tables within the 100 ms the route promises and
//! decodes from the next keyframe, ten readers read it at once, and go2rtc
//! 1.9.15's `stream.ts` of the same camera is the peer: the same commands read
//! it, and what they say is printed for the record. Skipped (and passed) when
//! FFmpeg or go2rtc is absent.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::net::SocketAddr;
use std::process::Stdio;
use std::time::{Duration, Instant};

use common::raw::{first_byte, read_chunked};
use common::*;
use oxrtc::App;
use oxrtc_api::config::parse;
use serde_json::Value;
use tokio::process::Command;

const USER: &str = "admin";
const PASS: &str = "s3cret-api";
const ANY: &str = "127.0.0.1:0";

fn url(api: SocketAddr, path: &str) -> String {
    format!("http://{USER}:{PASS}@{api}{path}")
}

/// `ffmpeg` decoding `input` for `seconds`: how it exited and everything it
/// said at the warning level.
async fn decode(tools: &Tools, input: &str, seconds: u32) -> (bool, String) {
    let output = Command::new(&tools.ffmpeg)
        .args(["-hide_banner", "-v", "warning", "-xerror", "-i", input, "-t", &seconds.to_string()])
        .args(["-f", "null", "-"])
        .stdin(Stdio::null())
        .output()
        .await
        .unwrap();
    (output.status.success(), String::from_utf8_lossy(&output.stderr).trim().to_owned())
}

/// What ffprobe reads of `input`: its streams' codec names and the container.
async fn probe_streams(tools: &Tools, input: &str) -> Value {
    let output = Command::new(&tools.ffprobe)
        .args(["-v", "error", "-show_entries", "stream=codec_name,codec_type,sample_rate,channels"])
        .args(["-show_entries", "format=format_name", "-of", "json", input])
        .stdin(Stdio::null())
        .output()
        .await
        .unwrap();
    assert!(output.status.success(), "ffprobe: {}", String::from_utf8_lossy(&output.stderr));
    serde_json::from_slice(&output.stdout).unwrap()
}

/// The codecs of a probed input, sorted.
fn codec_names(probed: &Value) -> Vec<String> {
    let mut names: Vec<String> =
        probed["streams"].as_array().unwrap().iter().map(|s| s["codec_name"].as_str().unwrap().to_owned()).collect();
    names.sort();
    names
}

/// How many pictures `ffmpeg` decodes from the file, and what it said.
async fn decoded_pictures(tools: &Tools, file: &std::path::Path) -> (u64, String) {
    let output = Command::new(&tools.ffmpeg)
        .args(["-hide_banner", "-v", "error", "-i"])
        .arg(file)
        .args(["-map", "0:v:0", "-f", "null", "-", "-progress", "pipe:1", "-nostats"])
        .stdin(Stdio::null())
        .output()
        .await
        .unwrap();
    let said = String::from_utf8_lossy(&output.stdout);
    let frames = said.lines().filter_map(|l| l.strip_prefix("frame=")?.trim().parse::<u64>().ok()).max().unwrap_or(0);
    (frames, String::from_utf8_lossy(&output.stderr).trim().to_owned())
}

/// The transport packets of `bytes` (aligned on a sync byte): each PID and
/// whether the packet starts a PES or a section.
fn pids(bytes: &[u8]) -> Vec<(u16, bool)> {
    assert!(bytes.len().is_multiple_of(188) && bytes.chunks(188).all(|p| p[0] == 0x47), "whole packets");
    bytes.chunks(188).map(|p| ((u16::from(p[1] & 0x1F) << 8) | u16::from(p[2]), p[1] & 0x40 != 0)).collect()
}

#[tokio::test]
async fn ffmpeg_reads_stream_ts_in_silence_and_a_reader_that_joins_late_syncs_on_the_tables() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    let camera = FakeCamera::start_with_aac(&tools).await;
    let text = format!(
        "api:\n  listen: \"{ANY}\"\n  username: \"{USER}\"\n  password: \"{PASS}\"\n\
         rtsp:\n  listen: \"{ANY}\"\nwebrtc:\n  listen: \"{ANY}\"\n  candidates: []\n\
         ffmpeg:\n  bin: \"{}\"\n\
         streams:\n  sound: \"{}\"\n  silent: \"{}\"\n",
        tools.ffmpeg.display(),
        camera.url("with_sound"),
        camera.url("h264"),
    );
    let app = App::start(&parse(&text).unwrap().0, None).await.unwrap();
    let api = app.addresses().api;
    let peer = SocketAddr::from(([127, 0, 0, 1], camera.api_port));
    let dir = temp_dir("stream-ts");

    // What it carries, as ffprobe reads it: MPEG-TS with H.264 and AAC.
    let ts = url(api, "/api/stream.ts?src=sound");
    let probed = probe_streams(&tools, &ts).await;
    assert_eq!(probed["format"]["format_name"], "mpegts", "{probed}");
    assert_eq!(codec_names(&probed), ["aac", "h264"], "{probed}");

    let began = Instant::now();
    // FFmpeg decodes five seconds of it, and warns of nothing.
    let (ok, said) = decode(&tools, &url(api, "/api/stream.ts?src=sound&duration=5"), 30).await;
    assert!(ok && said.is_empty(), "FFmpeg reads it in silence: ok {ok}, said {said:?}");
    assert!(began.elapsed() < Duration::from_secs(14), "ended on its duration: {:?}", began.elapsed());
    // go2rtc 1.9.15's, read by the same command, for the record.
    let (their_ok, their_said) = decode(&tools, &format!("http://{peer}/api/stream.ts?src=with_sound"), 5).await;
    eprintln!("go2rtc 1.9.15 stream.ts read by ffmpeg -v warning: ok {their_ok}, said {their_said:?}");

    // A reader that joins in the middle, at an offset that is no packet's. The tables come within
    // 100 ms, whatever the offset, and FFmpeg finds both tracks and decodes.
    let (head, body) = read_chunked(api, "/api/stream.ts?src=sound".to_owned(), 4, true).await;
    assert!(head.to_ascii_lowercase().contains("content-type: video/mp2t"), "{head}");
    assert!(body.len() > 700_000, "{} bytes in 4 s", body.len());
    assert_eq!(body.len() % 188, 0, "whole packets");
    let seen = pids(&body);
    assert_eq!((seen[0].0, seen[1].0), (0, 0x1000), "the tables first");
    let tables: Vec<usize> = (0..seen.len()).filter(|&i| seen[i].0 == 0).collect();
    // The tables are never more than 100 ms of media apart, by the program
    // clock the pictures carry (a keyframe is thousands of packets, so the
    // gap is not counted in them), one picture's spacing more at most.
    let clock: Vec<(usize, u64)> = body
        .chunks(188)
        .enumerate()
        .filter_map(|(i, p)| {
            let (pcr, adaptation) = (p[3] & 0x20 != 0 && p[4] >= 7 && p[5] & 0x10 != 0, p[3] & 0x20 != 0);
            (adaptation && pcr).then(|| {
                let base = (u64::from(p[6]) << 25)
                    | (u64::from(p[7]) << 17)
                    | (u64::from(p[8]) << 9)
                    | (u64::from(p[9]) << 1)
                    | (u64::from(p[10]) >> 7);
                (i, base)
            })
        })
        .collect();
    let at = |packet: usize| clock.iter().find(|(i, _)| *i > packet).map(|(_, base)| *base);
    let longest = tables.windows(2).filter_map(|w| Some(at(w[1])?.saturating_sub(at(w[0])?))).max().unwrap();
    eprintln!("the tables are at most {} ms apart over 4 s", longest / 90);
    assert!(longest <= 90 * 150, "{} ms between two copies of the tables", longest / 90);
    let keyframes: Vec<usize> = (0..seen.len())
        .filter(|&i| seen[i].0 == 0x100 && seen[i].1 && body[i * 188 + 3] & 0x20 != 0 && body[i * 188 + 5] & 0x40 != 0)
        .collect();
    eprintln!("keyframes at packets {keyframes:?} of {}", seen.len());
    let cut = dir.join("mid.ts");
    // The cut starts 20 001 bytes before the second keyframe: no packet
    // starts there, and the keyframe is the first picture it can decode.
    let from = keyframes[1] * 188 - 20_001;
    std::fs::write(&cut, &body[from..from + 400_000]).unwrap();
    let probed = probe_streams(&tools, cut.to_str().unwrap()).await;
    assert_eq!(codec_names(&probed), ["aac", "h264"], "a late reader finds both tracks");
    let (pictures, errors) = decoded_pictures(&tools, &cut).await;
    assert!(pictures >= 10, "{pictures} pictures decoded from the cut; FFmpeg said {errors:?}");

    // Ten readers at once: each begins with the tables and has whole packets.
    let mut readers = Vec::new();
    for _ in 0..10 {
        readers.push(tokio::spawn(read_chunked(api, "/api/stream.ts?src=sound".to_owned(), 2, true)));
    }
    for reader in readers {
        let (head, body) = reader.await.unwrap();
        let head = head.to_ascii_lowercase();
        assert!(head.starts_with("http/1.1 200") && head.contains("transfer-encoding: chunked"), "{head}");
        assert!(head.contains("cache-control: no-store") && !head.contains("content-length"), "{head}");
        let whole = &body[..body.len() / 188 * 188];
        let seen = pids(whole);
        assert!(seen.len() > 400 && (seen[0].0, seen[1].0) == (0, 0x1000), "{} packets", seen.len());
    }

    // The record: bytes a second and the wait before the first picture's bytes.
    let (_, ours) = read_chunked(api, "/api/stream.ts?src=sound".to_owned(), 3, true).await;
    let (_, theirs) = read_chunked(peer, "/api/stream.ts?src=with_sound".to_owned(), 3, false).await;
    let (our_head, our_first) = first_byte(api, "/api/stream.ts?src=sound", true).await;
    let (their_head, their_first) = first_byte(peer, "/api/stream.ts?src=with_sound", false).await;
    eprintln!(
        "stream.ts, a camera's H.264 and AAC: oxrtc {} bytes in 3 s, head {our_head:?}, first bytes {our_first:?}; \
         go2rtc 1.9.15 {} bytes in 3 s, head {their_head:?}, first bytes {their_first:?}",
        ours.len(),
        theirs.len()
    );

    // A camera with no sound is video alone; an `audio` filter that no track
    // meets leaves the picture.
    let probed = probe_streams(&tools, &url(api, "/api/stream.ts?src=silent")).await;
    assert_eq!(codec_names(&probed), ["h264"], "{probed}");
    camera.stop().await;
    remove_dir(&dir).await;
    assert!(app.shutdown().await);
}

#[tokio::test]
async fn an_h265_camera_is_written_as_it_is_and_as_h264_when_the_reader_asks_for_h264() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    let camera = FakeCamera::start(&tools).await;
    let text = format!(
        "api:\n  listen: \"{ANY}\"\n  username: \"{USER}\"\n  password: \"{PASS}\"\n\
         rtsp:\n  listen: \"{ANY}\"\nwebrtc:\n  listen: \"{ANY}\"\n  candidates: []\n\
         ffmpeg:\n  bin: \"{}\"\n  h265_to_h264: true\n\
         streams:\n  hevc: \"{}\"\n",
        tools.ffmpeg.display(),
        camera.url("h265"),
    );
    let app = App::start(&parse(&text).unwrap().0, None).await.unwrap();
    let api = app.addresses().api;
    // The camera's own H.265 by default (as stream.mp4: no transcode a reader did not ask for).
    let probed = probe_streams(&tools, &url(api, "/api/stream.ts?src=hevc")).await;
    assert_eq!(codec_names(&probed), ["hevc"], "{probed}");
    // `video=h264`: the stream's H.264 derived from it, read by FFmpeg in silence.
    let derived = url(api, "/api/stream.ts?src=hevc&video=h264");
    let probed = probe_streams(&tools, &derived).await;
    assert_eq!(codec_names(&probed), ["h264"], "{probed}");
    let (ok, said) = decode(&tools, &derived, 3).await;
    assert!(ok && said.is_empty(), "FFmpeg reads the derived H.264 in silence: ok {ok}, said {said:?}");
    camera.stop().await;
    assert!(app.shutdown().await);
}

/// Headless Edge plays the response through mpegts.js (Media Source
/// Extensions): the picture starts, its time follows the wall clock, its
/// frames are decoded and lit. Needs Edge, Playwright and mpegts.js installed
/// outside the repository (`OXRTC_MPEGTS_FROM`, `npm install mpegts.js` in a
/// scratch directory; `OXRTC_PLAYWRIGHT_FROM` names the openIVR frontend's
/// `package.json` in a lane's clone): run by hand,
/// `cargo test -p oxrtc --test stream_ts -- --ignored`. The server answers without a credential, which a page's fetch
/// cannot carry.
#[tokio::test]
#[ignore = "needs headless Edge, Playwright and mpegts.js (OXRTC_MPEGTS_FROM)"]
async fn edge_plays_stream_ts_through_mpegts_js() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    let camera = FakeCamera::start_with_aac(&tools).await;
    let text = format!(
        "api:\n  listen: \"{ANY}\"\n  allow_unauthenticated: true\n\
         rtsp:\n  listen: \"{ANY}\"\nwebrtc:\n  listen: \"{ANY}\"\n  candidates: []\n\
         ffmpeg:\n  bin: \"{}\"\n\
         streams:\n  sound: \"{}\"\n",
        tools.ffmpeg.display(),
        camera.url("with_sound"),
    );
    let app = App::start(&parse(&text).unwrap().0, None).await.unwrap();
    let api = app.addresses().api;
    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/api/tests/browser/stream_ts.mjs");
    let play = |address: String| {
        let script = script.clone();
        async move { Command::new("node").arg(&script).arg(address).arg("6").stdin(Stdio::null()).output().await.unwrap() }
    };
    let ours = play(format!("http://{api}/api/stream.ts?src=sound")).await;
    let said = String::from_utf8_lossy(&ours.stdout).into_owned();
    eprintln!("oxrtc: {said}");
    assert!(ours.status.success(), "Edge did not play stream.ts: {said} {}", String::from_utf8_lossy(&ours.stderr));
    // go2rtc 1.9.15's, for the record.
    let theirs = play(format!("http://127.0.0.1:{}/api/stream.ts?src=with_sound", camera.api_port)).await;
    eprintln!("go2rtc: {}", String::from_utf8_lossy(&theirs.stdout));
    camera.stop().await;
    assert!(app.shutdown().await);
}
