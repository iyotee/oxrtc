//! F30 WEB3 on the real path: VP8, VP9 and AV1 as FFmpeg's encoders write them,
//! published over RTSP into go2rtc 1.9.15 and MediaMTX 1.21.3 (the references'
//! camera side), read by this client. The encoder's own output is teed into an IVF
//! file at the same time, so what the client hands on is compared, picture by
//! picture and byte by byte, with what the encoder wrote, from the first key frame
//! the client saw; then FFmpeg decodes what the client handed on.
//!
//! The go2rtc rows skip themselves when go2rtc, FFmpeg or an encoder is missing
//! (a failure where `OXRTC_NO_SKIP` is set); the MediaMTX rows are `#[ignore]`d, as
//! `peers.rs`'s: CI has none (`OXRTC_MEDIAMTX`, `cargo test ... -- --ignored`).
// Test code: a failed expectation is a panic by design.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::path::Path;
use std::process::Command as StdCommand;
use std::time::Duration;

use common::peers::Go2rtc;
use common::real::{DEFAULT_FFMPEG, DEFAULT_MEDIAMTX, Scratch, program, spawn};
use oxrtc_core::{Codec, ConsumerTag, Event, Frame, Stream, TrackInfo, Want};

/// What a codec is encoded with: real time, no look-ahead, a key frame a second.
struct Encoder {
    codec: Codec,
    name: &'static str,
    fourcc: &'static [u8; 4],
    args: &'static [&'static str],
}

const ENCODERS: [Encoder; 3] = [
    Encoder {
        codec: Codec::Vp8,
        name: "libvpx",
        fourcc: b"VP80",
        args: &[
            "-c:v",
            "libvpx",
            "-deadline",
            "realtime",
            "-cpu-used",
            "8",
            "-lag-in-frames",
            "0",
            "-auto-alt-ref",
            "0",
        ],
    },
    Encoder {
        codec: Codec::Vp9,
        name: "libvpx-vp9",
        fourcc: b"VP90",
        args: &["-c:v", "libvpx-vp9", "-deadline", "realtime", "-cpu-used", "8", "-lag-in-frames", "0", "-row-mt", "1"],
    },
    Encoder {
        codec: Codec::Av1,
        name: "libaom-av1",
        fourcc: b"AV01",
        args: &["-c:v", "libaom-av1", "-usage", "realtime", "-cpu-used", "8", "-lag-in-frames", "0", "-row-mt", "1"],
    },
];

fn has_encoder(ffmpeg: &Path, name: &str) -> bool {
    let out = StdCommand::new(ffmpeg).args(["-hide_banner", "-encoders"]).output().unwrap();
    String::from_utf8_lossy(&out.stdout).contains(&format!(" {name} "))
}

/// Whether this FFmpeg's RTP muxer can write `encoder`'s codec: FFmpeg 7.1 (Debian
/// 13) has no AV1 packetizer ("Unsupported codec av1": measured on 7.1.5), 8.0 has
/// it behind `-strict experimental`. That is a limit of the camera side the test
/// plays, not of the client, so the row says so and goes on: the depacketizer's own
/// proof on AV1 packets is `oxrtc-depacketize`'s `web_video_rtp.rs`, which reads
/// captured packets and needs no muxer.
fn rtp_can_carry(ffmpeg: &Path, encoder: &Encoder) -> bool {
    let mut args: Vec<&str> = "-v error -f lavfi -i color=c=black:s=64x64:r=25 -frames:v 2".split(' ').collect();
    args.extend(encoder.args);
    args.extend("-strict experimental -f rtp rtp://127.0.0.1:9".split(' '));
    let out = StdCommand::new(ffmpeg).args(args).output().unwrap();
    !String::from_utf8_lossy(&out.stderr).contains("Could not write header")
}

/// Whether the row of `encoder` is left out, which only an FFmpeg before 8.0
/// (libavformat 62) may ask for: the CI's Linux jobs have one, its Windows job has
/// 8.0.1, so the AV1 row runs there and a muxer that lost AV1 is a failure.
fn left_out(ffmpeg: &Path, encoder: &Encoder) -> bool {
    if rtp_can_carry(ffmpeg, encoder) {
        return false;
    }
    let out = StdCommand::new(ffmpeg).arg("-version").output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    let line = said.lines().find_map(|l| l.strip_prefix("libavformat")).unwrap_or_default();
    let major: u32 = line.split('.').next().unwrap_or_default().trim().parse().unwrap();
    assert!(encoder.codec == Codec::Av1 && major < 62, "libavformat {major} cannot write {:?} over RTP", encoder.codec);
    eprintln!("SKIP: FFmpeg before 8.0 has no AV1 packetizer");
    true
}

/// The frames of an IVF file.
fn ivf_frames(path: &Path) -> Vec<Vec<u8>> {
    let bytes = std::fs::read(path).unwrap();
    let mut at = usize::from(u16::from_le_bytes([bytes[6], bytes[7]]));
    let mut frames = Vec::new();
    while at + 12 <= bytes.len() {
        let size = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        let Some(frame) = bytes.get(at + 12..at + 12 + size) else { break };
        frames.push(frame.to_vec());
        at += 12 + size;
    }
    frames
}

/// An IVF file of `frames` (AV1 units get their temporal delimiter back, which the
/// container wants and the client does not carry).
fn write_ivf(path: &Path, encoder: &Encoder, frames: &[std::sync::Arc<Frame>]) {
    let mut out = b"DKIF".to_vec();
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(encoder.fourcc);
    out.extend_from_slice(&640u16.to_le_bytes());
    out.extend_from_slice(&360u16.to_le_bytes());
    out.extend_from_slice(&25u32.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&u32::try_from(frames.len()).unwrap().to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    for (i, frame) in frames.iter().enumerate() {
        let mut data = if encoder.codec == Codec::Av1 { vec![0x12, 0x00] } else { Vec::new() };
        data.extend_from_slice(&frame.data);
        out.extend_from_slice(&u32::try_from(data.len()).unwrap().to_le_bytes());
        out.extend_from_slice(&(i as u64).to_le_bytes());
        out.extend_from_slice(&data);
    }
    std::fs::write(path, out).unwrap();
}

/// Reads frames from `stream` until `count` came or `within` ran out; the track
/// list as last announced comes with them.
async fn read(
    stream: &std::sync::Arc<Stream>,
    count: usize,
    within: Duration,
) -> (Vec<std::sync::Arc<Frame>>, Vec<TrackInfo>) {
    let want = Want::from_query("video").unwrap();
    let deadline = tokio::time::Instant::now() + within;
    let mut sub = loop {
        match stream.subscribe(&want, ConsumerTag::new("t")).await {
            Ok(sub) => break sub,
            Err(_) if tokio::time::Instant::now() < deadline => tokio::time::sleep(Duration::from_millis(100)).await,
            Err(e) => panic!("no subscription: {e:?}: {:?}", stream.snapshot().sources),
        }
    };
    let (mut frames, mut tracks) = (Vec::new(), Vec::new());
    while frames.len() < count {
        match tokio::time::timeout_at(deadline, sub.recv()).await {
            Ok(Ok(Event::Frame { frame, .. })) => frames.push(frame),
            Ok(Ok(Event::Tracks(t))) => tracks = t.to_vec(),
            Ok(Ok(Event::Discontinuity)) => {}
            _ => break,
        }
    }
    (frames, tracks)
}

/// FFmpeg decoding `path`: how many pictures it made, and whether it said anything.
fn decode(ffmpeg: &Path, path: &Path) -> (usize, String) {
    let out =
        StdCommand::new(ffmpeg).args(["-v", "error", "-i"]).arg(path).args(["-f", "framemd5", "-"]).output().unwrap();
    let md5 = String::from_utf8_lossy(&out.stdout);
    let pictures = md5.lines().filter(|l| !l.starts_with('#') && !l.is_empty()).count();
    (pictures, String::from_utf8_lossy(&out.stderr).trim().to_owned())
}

/// The encoder's arguments, then the tee of the reference file and the server.
fn publisher(ffmpeg: &Path, encoder: &Encoder, scratch: &Scratch, target: &str) -> tokio::process::Child {
    let reference = scratch.0.join("reference.ivf");
    let mut args: Vec<String> =
        "-v error -re -f lavfi -i testsrc2=size=640x360:rate=25 -t 12".split(' ').map(str::to_owned).collect();
    args.extend(encoder.args.iter().map(|a| (*a).to_owned()));
    args.extend(
        "-pix_fmt yuv420p -g 25 -keyint_min 25 -b:v 600k -strict experimental -map 0:v -f tee"
            .split(' ')
            .map(str::to_owned),
    );
    args.push(format!(
        "[f=ivf]{}|[f=rtsp:rtsp_transport=tcp]{target}",
        reference.display().to_string().replace('\\', "/")
    ));
    spawn(ffmpeg, &args, &scratch.0, "publisher.log")
}

/// Plays `encoder`'s clip through the server at `url` and checks what the client hands on.
async fn check(encoder: &Encoder, ffmpeg: &Path, scratch: &Scratch, url: &str, publisher: &mut tokio::process::Child) {
    let hub = common::hub(vec![]);
    let stream = hub.upsert("cam", &[format!("{url}#timeout=30")]).unwrap();
    let viewer = common::camera::demand(&stream);
    let (frames, tracks) = read(&stream, 60, Duration::from_secs(40)).await;
    viewer.abort();
    // The encoder's file is whole once it has ended.
    let _ = tokio::time::timeout(Duration::from_secs(40), publisher.wait()).await;
    let name = encoder.name;
    assert!(frames.len() >= 40, "{name}: {} frames", frames.len());
    assert!(frames[0].keyframe, "{name}: the first frame is not a key frame");
    assert_eq!(tracks[0].codec, encoder.codec, "{name}: {tracks:?}");
    assert!(!matches!(tracks[0].params, oxrtc_core::CodecParams::None), "{name}: {tracks:?}");
    // The encoder's own frames, from the key frame the client began at.
    let reference = ivf_frames(&scratch.0.join("reference.ivf"));
    // An IVF frame of AV1 starts with a temporal delimiter; the client's unit has none.
    let normalize = |tu: &[u8]| -> Vec<u8> {
        if encoder.codec == Codec::Av1 { tu.strip_prefix(&[0x12, 0x00]).unwrap_or(tu).to_vec() } else { tu.to_vec() }
    };
    let start = reference
        .iter()
        .position(|f| normalize(f) == frames[0].data[..])
        .unwrap_or_else(|| panic!("{name}: the first key frame is no frame the encoder wrote"));
    for (i, frame) in frames.iter().enumerate() {
        assert_eq!(
            Some(&frame.data[..]),
            reference.get(start + i).map(|f| normalize(f)).as_deref(),
            "{name}: frame {i}"
        );
    }
    let dump = scratch.0.join("client.ivf");
    write_ivf(&dump, encoder, &frames);
    let (pictures, complaints) = decode(ffmpeg, &dump);
    assert_eq!((pictures, complaints.as_str()), (frames.len(), ""), "{name}: FFmpeg decoding the client's frames");
}

async fn through_go2rtc(encoder: &Encoder) {
    let Some(ffmpeg) = program("OXRTC_FFMPEG", DEFAULT_FFMPEG) else { return };
    if !has_encoder(&ffmpeg, encoder.name) {
        common::skip(&format!("this FFmpeg has no {}", encoder.name));
        return;
    }
    if left_out(&ffmpeg, encoder) {
        return;
    }
    let Some(go2rtc) = Go2rtc::start("  cam:\n").await else { return };
    let scratch = Scratch::new("web-video-go2rtc");
    let url = format!("rtsp://127.0.0.1:{}/cam", go2rtc.rtsp);
    let mut publisher = publisher(&ffmpeg, encoder, &scratch, &url);
    tokio::time::sleep(Duration::from_secs(3)).await;
    check(encoder, &ffmpeg, &scratch, &url, &mut publisher).await;
}

async fn through_mediamtx(encoder: &Encoder) {
    let (Some(mediamtx), Some(ffmpeg)) =
        (program("OXRTC_MEDIAMTX", DEFAULT_MEDIAMTX), program("OXRTC_FFMPEG", DEFAULT_FFMPEG))
    else {
        return;
    };
    if !has_encoder(&ffmpeg, encoder.name) {
        common::skip(&format!("this FFmpeg has no {}", encoder.name));
        return;
    }
    if left_out(&ffmpeg, encoder) {
        return;
    }
    let scratch = Scratch::new("web-video-mediamtx");
    let port = common::free_port();
    let off = ["api", "metrics", "pprof", "playback", "rtmp", "hls", "webrtc", "srt", "moq"]
        .map(|protocol| format!("{protocol}: no\n"))
        .concat();
    // Its UDP ports are named too: two servers of two tests never share the defaults.
    let (rtp, rtcp) = common::udp_camera::udp_pair().await;
    let (rtp_port, rtcp_port) = (rtp.local_addr().unwrap().port(), rtcp.local_addr().unwrap().port());
    drop((rtp, rtcp));
    let config = format!(
        "{off}rtspTransports: [tcp]\nrtspAddress: 127.0.0.1:{port}\nrtpAddress: 127.0.0.1:{rtp_port}\n\
         rtcpAddress: 127.0.0.1:{rtcp_port}\npaths:\n  cam:\n"
    );
    std::fs::write(scratch.0.join("mediamtx.yml"), config).unwrap();
    let _server = spawn(&mediamtx, &["mediamtx.yml".to_owned()], &scratch.0, "mediamtx.log");
    tokio::time::sleep(Duration::from_secs(2)).await;
    let url = format!("rtsp://127.0.0.1:{port}/cam");
    let mut publisher = publisher(&ffmpeg, encoder, &scratch, &url);
    tokio::time::sleep(Duration::from_secs(3)).await;
    check(encoder, &ffmpeg, &scratch, &url, &mut publisher).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn go2rtc_serves_vp8_and_the_client_hands_on_the_encoders_frames() {
    through_go2rtc(&ENCODERS[0]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn go2rtc_serves_vp9_and_the_client_hands_on_the_encoders_frames() {
    through_go2rtc(&ENCODERS[1]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn go2rtc_serves_av1_and_the_client_hands_on_the_encoders_frames() {
    through_go2rtc(&ENCODERS[2]).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs OXRTC_MEDIAMTX"]
async fn mediamtx_serves_vp8_and_the_client_hands_on_the_encoders_frames() {
    through_mediamtx(&ENCODERS[0]).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs OXRTC_MEDIAMTX"]
async fn mediamtx_serves_vp9_and_the_client_hands_on_the_encoders_frames() {
    through_mediamtx(&ENCODERS[1]).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs OXRTC_MEDIAMTX"]
async fn mediamtx_serves_av1_and_the_client_hands_on_the_encoders_frames() {
    through_mediamtx(&ENCODERS[2]).await;
}
