//! What FFmpeg publishes, codec by codec (F13P3): each codec FFmpeg can send
//! over RTSP is published into the binary's own server and read back by
//! FFmpeg when the server carries it (`accepts_publish`), and refused with a
//! `415` when it does not; a publication that mixes a carried codec with one
//! that is not keeps the good track. The real FFmpeg writes the SDP (static
//! payload types with no rtpmap, AAC's `mode=AAC-hbr`, H.265's three
//! `sprop-` sets), so what this proves is what real publishers send.
//! Skipped (and passed) when FFmpeg or go2rtc is absent, and per codec when
//! this FFmpeg has no encoder for it (a failure where `OXRTC_NO_SKIP` is set).
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::net::SocketAddr;
use std::process::Stdio;
use std::time::{Duration, Instant};

use common::*;
use oxrtc::App;
use oxrtc_api::config::parse;
use oxrtc_core::Codec;
use oxrtc_rtsp_server::accepts_publish;
use tokio::process::{Child, Command};

const USER: &str = "admin";
const PASS: &str = "s3cret-api";
const ANY: &str = "127.0.0.1:0";

/// One thing FFmpeg can publish: its encoder, the arguments that make its
/// input, the codec the server sees, and the name `ffprobe` gives it back.
struct Case {
    name: &'static str,
    encoder: &'static str,
    input: &'static [&'static str],
    codec: Codec,
    probe: &'static str,
}

const VIDEO: &[&str] = &["-f", "lavfi", "-i", "testsrc=size=320x240:rate=25"];
const AUDIO: &[&str] = &["-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000"];

const CASES: &[Case] = &[
    Case {
        name: "h264",
        encoder: "libx264",
        input: &["-c:v", "libx264", "-preset", "ultrafast", "-g", "25", "-pix_fmt", "yuv420p"],
        codec: Codec::H264,
        probe: "h264",
    },
    Case {
        name: "h265",
        encoder: "libx265",
        input: &["-c:v", "libx265", "-preset", "ultrafast", "-x265-params", "keyint=25:log-level=error"],
        codec: Codec::H265,
        probe: "hevc",
    },
    Case {
        name: "mjpeg",
        encoder: "mjpeg",
        // FFmpeg's RTP/JPEG refuses the encoder's optimized Huffman tables
        // ("RFC 2435 requires standard Huffman tables"): the default ones.
        input: &["-c:v", "mjpeg", "-huffman", "default", "-pix_fmt", "yuvj420p"],
        codec: Codec::Jpeg,
        probe: "mjpeg",
    },
    Case {
        name: "vp8",
        encoder: "libvpx",
        input: &["-c:v", "libvpx", "-g", "25", "-pix_fmt", "yuv420p"],
        codec: Codec::Vp8,
        probe: "vp8",
    },
    Case { name: "aac", encoder: "aac", input: &["-c:a", "aac"], codec: Codec::Aac, probe: "aac" },
    Case { name: "opus", encoder: "libopus", input: &["-c:a", "libopus"], codec: Codec::Opus, probe: "opus" },
    Case {
        name: "pcm_alaw",
        encoder: "pcm_alaw",
        input: &["-c:a", "pcm_alaw", "-ar", "8000", "-ac", "1"],
        codec: Codec::Pcma,
        probe: "pcm_alaw",
    },
    Case {
        name: "pcm_mulaw",
        encoder: "pcm_mulaw",
        input: &["-c:a", "pcm_mulaw", "-ar", "8000", "-ac", "1"],
        codec: Codec::Pcmu,
        probe: "pcm_mulaw",
    },
    Case {
        name: "g722",
        encoder: "g722",
        input: &["-c:a", "g722", "-ar", "16000", "-ac", "1"],
        codec: Codec::G722,
        probe: "g722",
    },
    Case {
        name: "pcm_s16be",
        encoder: "pcm_s16be",
        input: &["-c:a", "pcm_s16be", "-ar", "44100", "-ac", "2"],
        codec: Codec::L16,
        probe: "pcm_s16be",
    },
    Case { name: "mp3", encoder: "libmp3lame", input: &["-c:a", "libmp3lame"], codec: Codec::MpegAudio, probe: "mp3" },
    // F30 MPG4.
    Case { name: "mpeg4", encoder: "mpeg4", input: &["-c:v", "mpeg4"], codec: Codec::Mpeg4Video, probe: "mpeg4" },
    Case {
        name: "mpeg2video",
        encoder: "mpeg2video",
        input: &["-c:v", "mpeg2video", "-pix_fmt", "yuv420p"],
        codec: Codec::Mpeg12Video,
        probe: "mpeg2video",
    },
    Case { name: "mp2", encoder: "mp2", input: &["-c:a", "mp2"], codec: Codec::MpegAudio, probe: "mp2" },
];

fn is_video(case: &Case) -> bool {
    case.codec.kind() == oxrtc_core::MediaKind::Video
}

fn config(tools: &Tools, names: &[String]) -> String {
    let streams: String = names.iter().map(|n| format!("  {n}: \"publisher:\"\n")).collect();
    format!(
        "api:\n  listen: \"{ANY}\"\n  username: \"{USER}\"\n  password: \"{PASS}\"\n\
         rtsp:\n  listen: \"{ANY}\"\n  publish: streams\n\
         webrtc:\n  listen: \"{ANY}\"\n  candidates: []\n\
         ffmpeg:\n  bin: \"{}\"\n\
         streams:\n{streams}",
        tools.ffmpeg.display(),
    )
}

/// An FFmpeg that publishes `cases` (at most one video and one audio) into `url`, until killed.
fn publisher(tools: &Tools, url: &str, cases: &[&Case]) -> Child {
    let maps: Vec<String> = (0..cases.len()).map(|i| i.to_string()).collect();
    let mut args: Vec<&str> = vec!["-hide_banner", "-loglevel", "error"];
    for case in cases {
        args.push("-re");
        args.extend(if is_video(case) { VIDEO } else { AUDIO });
    }
    for (index, case) in cases.iter().enumerate() {
        args.extend(["-map", &maps[index]]);
        args.extend(case.input.iter().copied());
    }
    args.extend(["-t", "60", "-rtsp_transport", "tcp", "-f", "rtsp", url]);
    Command::new(&tools.ffmpeg)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("ffmpeg starts")
}

async fn has_encoder(tools: &Tools, encoder: &str) -> bool {
    let out = Command::new(&tools.ffmpeg).args(["-hide_banner", "-encoders"]).output().await.unwrap();
    String::from_utf8_lossy(&out.stdout).lines().any(|l| l.split_whitespace().nth(1) == Some(encoder))
}

async fn state(api: SocketAddr, name: &str) -> serde_json::Value {
    let listing: serde_json::Value =
        Request::new("GET", &format!("/api/streams?src={name}")).auth(USER, PASS).send(api).await.json();
    listing["sources"][0]["state"].clone()
}

/// What an FFmpeg that was refused said, once it exited with an error within `within`.
async fn refusal(child: &mut Child, within: Duration) -> Option<String> {
    use tokio::io::AsyncReadExt;
    let status = tokio::time::timeout(within, child.wait()).await.ok()?.unwrap();
    let mut text = String::new();
    if let Some(mut stderr) = child.stderr.take() {
        let _ = stderr.read_to_string(&mut text).await;
    }
    assert!(!status.success(), "a refused publisher exits with an error: {text}");
    Some(text)
}

async fn published(api: SocketAddr, name: &str) -> bool {
    let deadline = Instant::now() + Duration::from_secs(40);
    while Instant::now() < deadline {
        if state(api, name).await == "publishing" {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    false
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_codec_ffmpeg_sends_is_carried_or_refused_with_a_415() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    let names: Vec<String> = CASES.iter().map(|c| format!("m_{}", c.name)).chain(["m_mixed".to_owned()]).collect();
    let app = App::start(&parse(&config(&tools, &names)).unwrap().0, None).await.unwrap();
    let addrs = app.addresses();
    let (api, rtsp) = (addrs.api, addrs.rtsp);
    let mut seen = 0;
    for case in CASES {
        if !has_encoder(&tools, case.encoder).await {
            skip(&format!("{}: this FFmpeg has no {}", case.name, case.encoder));
            continue;
        }
        seen += 1;
        let name = format!("m_{}", case.name);
        let mut ffmpeg = publisher(&tools, &format!("rtsp://{rtsp}/{name}"), &[case]);
        if accepts_publish(case.codec).is_yes() {
            assert!(published(api, &name).await, "{} is carried, yet nothing was published", case.name);
            // ffprobe ends the line of a stream that has side data (MPEG-2's) with a comma.
            let found = codecs(&tools, &format!("rtsp://{rtsp}/{name}")).await;
            assert_eq!(found.trim_end_matches(','), case.probe, "{}", case.name);
            let _ = ffmpeg.kill().await;
        } else {
            let said = refusal(&mut ffmpeg, Duration::from_secs(30)).await;
            let said = said.unwrap_or_else(|| panic!("{} is not carried, yet FFmpeg kept publishing", case.name));
            assert!(said.contains("415") || said.contains("Unsupported"), "{}: {said}", case.name);
            assert_ne!(state(api, &name).await, "publishing", "{}", case.name);
        }
    }
    assert!(seen >= 4, "only {seen} encoders found");
    drop(app);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_publication_with_a_codec_nobody_carries_keeps_its_good_track() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    let (h264, mp3) = (&CASES[0], &CASES[10]);
    for case in [h264, mp3] {
        if !has_encoder(&tools, case.encoder).await {
            return skip("this FFmpeg has no libx264 or libmp3lame");
        }
    }
    let names = vec!["m_mixed".to_owned()];
    let app = App::start(&parse(&config(&tools, &names)).unwrap().0, None).await.unwrap();
    let addrs = app.addresses();
    let (api, rtsp) = (addrs.api, addrs.rtsp);
    let mut ffmpeg = publisher(&tools, &format!("rtsp://{rtsp}/m_mixed"), &[h264, mp3]);
    assert!(published(api, "m_mixed").await, "the good track is published");
    let held = codecs(&tools, &format!("rtsp://{rtsp}/m_mixed")).await;
    let expected = if accepts_publish(Codec::MpegAudio).is_yes() { "h264,mp3" } else { "h264" };
    assert_eq!(held, expected);
    assert!(ffmpeg.try_wait().unwrap().is_none(), "the sender is not stopped by the track that is not carried");
    let _ = ffmpeg.kill().await;
    drop(app);
}
