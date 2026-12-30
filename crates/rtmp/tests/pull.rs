//! The `rtmp://` source in a hub, against real servers (FFmpeg 8.0.1
//! listening, MediaMTX 1.21.3, go2rtc 1.9.15) and against a scripted one for
//! what none of them does (Adobe authentication).
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use common::peers::tools::ffmpeg;
use common::peers::{free_port, go2rtc, mediamtx, start_go2rtc, start_mediamtx};
use common::{Amf, Wire, command};
use oxrtc_core::subscription::Event;
use oxrtc_core::{Codec, ConsumerTag, Drivers, Hub, Limits, MediaKind, Want};
use oxrtc_rtmp::RtmpFactory;
use oxrtc_rtmp::message::COMMAND_AMF0;
use tokio::net::TcpListener;
use tokio::process::{Child, Command};

fn hub() -> Arc<Hub> {
    let mut drivers = Drivers::new();
    drivers.register(Arc::new(RtmpFactory::new(Vec::new())));
    Hub::new(drivers, Limits::default())
}

/// The codecs of the stream at `url` and how many pictures and sound frames a
/// viewer got before it had `pictures` pictures (and, with sound, some of it).
async fn watch(url: String, pictures: usize, sound: bool) -> (Vec<Codec>, usize, usize) {
    let hub = hub();
    let stream = hub.upsert("cam", std::slice::from_ref(&url)).unwrap();
    let want = Want::all();
    let subscribed = tokio::time::timeout(Duration::from_secs(20), stream.subscribe(&want, ConsumerTag::new("t")));
    let mut sub = match subscribed.await {
        Ok(Ok(sub)) => sub,
        other => panic!("{url}: {:?} {:?}", other.map(|r| r.map(|_| ())), stream.snapshot().sources[0].last_error),
    };
    let (mut codecs, mut video, mut audio): (Vec<Codec>, usize, usize) = (Vec::new(), 0, 0);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while video < pictures || (sound && audio < 10) {
        let event = tokio::time::timeout_at(deadline, sub.recv()).await;
        let Ok(Ok(event)) = event else {
            panic!("{url}: {video} pictures, {audio} sound, {codecs:?}, {:?}", stream.snapshot().sources[0])
        };
        match event {
            Event::Tracks(tracks) => codecs = tracks.iter().map(|t| t.codec).collect(),
            Event::Frame { frame, .. } => match codecs.get(usize::from(frame.track)).map(|c| c.kind()) {
                Some(MediaKind::Audio) => audio += 1,
                _ => video += 1,
            },
            Event::Discontinuity => {}
        }
    }
    (codecs, video, audio)
}

/// The last error of a stream whose only source is `url`, once it has one.
async fn failure(url: String) -> String {
    let hub = hub();
    let stream = hub.upsert("cam", std::slice::from_ref(&url)).unwrap();
    let waiter = {
        let stream = stream.clone();
        tokio::spawn(async move { stream.subscribe(&Want::all(), ConsumerTag::new("t")).await.map(|_| ()) })
    };
    for _ in 0..200 {
        if let Some(error) = stream.snapshot().sources[0].last_error.clone() {
            waiter.abort();
            return error;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("{url}: no error");
}

/// FFmpeg making a live picture (and sound) into `out`.
fn camera(ffmpeg: &Path, video: &[&str], audio: bool, out: &[&str]) -> Child {
    let mut command = Command::new(ffmpeg);
    command.args(["-hide_banner", "-loglevel", "error", "-re", "-f", "lavfi", "-i", "testsrc2=size=320x240:rate=25"]);
    if audio {
        command.args(["-re", "-f", "lavfi", "-i", "sine=frequency=800:sample_rate=48000"]);
    }
    command.args(["-pix_fmt", "yuv420p", "-g", "25", "-bf", "0"]).args(video);
    if audio {
        command.args(["-c:a", "aac", "-ac", "2"]);
    }
    command.args(out).stdin(std::process::Stdio::null()).kill_on_drop(true).spawn().unwrap()
}

const H264: [&str; 6] = ["-c:v", "libx264", "-preset", "ultrafast", "-tune", "zerolatency"];
const H265: [&str; 6] = ["-c:v", "libx265", "-preset", "ultrafast", "-tune", "zerolatency"];

#[tokio::test]
async fn ffmpeg_listening_as_a_server_is_pulled() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let url = format!("rtmp://127.0.0.1:{}/live/cam", free_port());
    let _server = camera(&ffmpeg, &H264, true, &["-f", "flv", "-listen", "1", &url]);
    tokio::time::sleep(Duration::from_millis(700)).await;
    let (codecs, video, audio) = watch(url, 50, true).await;
    assert_eq!(codecs, [Codec::H264, Codec::Aac], "{video} {audio}");
}

#[tokio::test]
async fn mediamtx_paths_are_pulled_and_a_name_it_lacks_is_declined() {
    let (Some(ffmpeg), Some(binary)) = (ffmpeg(), mediamtx()) else { return };
    let (_server, rtsp, rtmp) = start_mediamtx(&binary, "  all_others:\n").await;
    let cases: [(&str, &[&str], bool, &[Codec]); 3] = [
        ("h264", &H264, true, &[Codec::H264, Codec::Aac]),
        ("mute", &H264, false, &[Codec::H264]),
        ("h265", &H265, true, &[Codec::H265, Codec::Aac]),
    ];
    for (name, video, sound, expected) in cases {
        let out = format!("rtsp://127.0.0.1:{rtsp}/{name}");
        let _camera = camera(&ffmpeg, video, sound, &["-f", "rtsp", "-rtsp_transport", "tcp", &out]);
        tokio::time::sleep(Duration::from_secs(2)).await;
        let (codecs, ..) = watch(format!("rtmp://127.0.0.1:{rtmp}/{name}"), 50, sound).await;
        assert_eq!(codecs, expected, "{name}");
    }
    let error = failure(format!("rtmp://127.0.0.1:{rtmp}/nothing")).await;
    assert!(error.starts_with("declined: "), "{error}");
    eprintln!("MediaMTX, a path it lacks: {error}");
}

#[tokio::test]
async fn go2rtc_streams_are_pulled_and_a_name_it_lacks_fails() {
    let (Some(ffmpeg), Some(binary)) = (ffmpeg(), go2rtc()) else { return };
    let (_server, rtsp, rtmp) = start_go2rtc(&binary, "  cam:\n").await;
    let out = format!("rtsp://127.0.0.1:{rtsp}/cam");
    let _camera = camera(&ffmpeg, &H264, true, &["-f", "rtsp", "-rtsp_transport", "tcp", &out]);
    tokio::time::sleep(Duration::from_secs(2)).await;
    let (codecs, ..) = watch(format!("rtmp://127.0.0.1:{rtmp}/cam"), 50, true).await;
    assert_eq!(codecs, [Codec::H264, Codec::Aac]);
    let error = failure(format!("rtmp://127.0.0.1:{rtmp}/nothing")).await;
    assert!(error.starts_with("declined: "), "{error}");
}

/// Reads up to the next `connect` and gives its transaction and payload.
async fn connect_of(wire: &mut Wire) -> (f64, Vec<u8>) {
    loop {
        let message = wire.next().await.expect("closed before connect");
        if message.type_id == COMMAND_AMF0
            && let Some((name, transaction, _)) = command(&message.payload)
            && name == "connect"
        {
            return (transaction, message.payload.to_vec());
        }
    }
}

/// A server that asks for Adobe credentials as an FMS does: who, then the
/// proof; `accepts` says whether it takes the proof. Returns what each
/// `connect` carried.
async fn adobe_server(listener: TcpListener, accepts: bool) -> Vec<String> {
    let rejections = [
        "[ AccessManager.Reject ] : [ code=403 need auth; authmod=adobe ] : ",
        "[ AccessManager.Reject ] : [ authmod=adobe ] : ?reason=needauth&user=alice&salt=c2FsdA==&challenge=Y2g=&opaque=b3A=",
        "[ AccessManager.Reject ] : [ authmod=adobe ] : ?reason=authfailed&user=alice",
    ];
    let mut seen = Vec::new();
    for (round, why) in rejections.iter().enumerate() {
        let (socket, _) = listener.accept().await.unwrap();
        let (mut wire, _) = Wire::accept(socket).await;
        let (transaction, payload) = connect_of(&mut wire).await;
        seen.push(String::from_utf8_lossy(&payload).into_owned());
        if round == 2 && accepts {
            // The proof is taken: welcome it, and close once it plays.
            wire.command(0, &[Amf::Text("_result"), Amf::Number(transaction), Amf::Null, Amf::Null]).await;
            while let Some(message) = wire.next().await {
                if command(&message.payload).is_some_and(|(n, ..)| n == "createStream") {
                    let values = [Amf::Text("_result"), Amf::Number(2.0), Amf::Null, Amf::Number(1.0)];
                    wire.command(0, &values).await;
                } else if command(&message.payload).is_some_and(|(n, ..)| n == "play") {
                    seen.push("play".to_owned());
                    break;
                }
            }
            return seen;
        }
        let status = [
            ("level", Amf::Text("error")),
            ("code", Amf::Text("NetConnection.Connect.Rejected")),
            ("description", Amf::Text(why)),
        ];
        wire.command(0, &[Amf::Text("_error"), Amf::Number(transaction), Amf::Null, Amf::Object(&status)]).await;
        // Read until the client hangs up, so that the answer is not cut off.
        while wire.next().await.is_some() {}
    }
    seen
}

#[tokio::test]
async fn adobe_authentication_is_answered_on_two_new_connections() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(adobe_server(listener, true));
    let hub = hub();
    let stream = hub.upsert("cam", &[format!("rtmp://alice:secret@127.0.0.1:{port}/live/cam")]).unwrap();
    let viewer = tokio::spawn(async move { stream.subscribe(&Want::all(), ConsumerTag::new("t")).await.map(|_| ()) });
    let seen = tokio::time::timeout(Duration::from_secs(10), server).await.unwrap().unwrap();
    viewer.abort();
    assert_eq!(seen.len(), 4, "{seen:?}");
    assert!(!seen[0].contains("authmod"), "{}", seen[0]);
    assert!(seen[1].contains("live?authmod=adobe&user=alice"), "{}", seen[1]);
    assert!(
        seen[2].contains("live?authmod=adobe&user=alice&challenge=") && seen[2].contains("&response="),
        "{}",
        seen[2]
    );
    assert!(seen.iter().all(|s| !s.contains("secret")), "the password went on the wire: {seen:?}");
    assert_eq!(seen[3], "play");
}

#[tokio::test]
async fn refused_credentials_end_as_an_authentication_error() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let _server = tokio::spawn(adobe_server(listener, false));
    let error = failure(format!("rtmp://alice:wrong@127.0.0.1:{port}/live/cam")).await;
    assert!(error.contains("authentication refused"), "{error}");
}
