//! go2rtc 1.9.15 and MediaMTX 1.21.3 on the other end of this crate's state
//! machines: what each answers a Flash Player 9 handshake with, what their
//! servers send a player, and their pulls from a server made of the crate.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::path::Path;
use std::time::{Duration, Instant};

use common::media::{Tag, clip, tags};
use common::peers::tools::{ffmpeg, run};
use common::peers::{go2rtc, mediamtx, start_go2rtc, start_mediamtx};
use common::{Amf, Wire, command, holds, media_message};
use oxrtc_rtmp::message::{AUDIO, COMMAND_AMF0, VIDEO};
use oxrtc_rtmp::{ChunkWriter, ClientHandshake, Control, Form, Message, Scheme};
use tokio::net::{TcpListener, TcpStream};

/// Whether the server at `port` answers a signed C1 in the digest form.
async fn answers_digest(port: u16, scheme: Scheme) -> (Form, Vec<u8>) {
    let socket = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let start = move |out: &mut Vec<u8>| ClientHandshake::digest(0, scheme, out).unwrap();
    let (_, handshake, received) = Wire::connect(socket, start).await;
    // S0, S1's time, then S1's version.
    (handshake.server_form(), received[5..9].to_vec())
}

/// `connect`, `createStream`, `play`, then `pictures` video messages:
/// everything the server said.
async fn play_from(port: u16, app: &str, name: &str, pictures: usize) -> Vec<Message> {
    let socket = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let start = |out: &mut Vec<u8>| ClientHandshake::plain(0, out).unwrap();
    let (mut wire, ..) = Wire::connect(socket, start).await;
    let url = format!("rtmp://127.0.0.1:{port}/{app}");
    let object = [("app", Amf::Text(app)), ("flashVer", Amf::Text("LNX 9,0,124,2")), ("tcUrl", Amf::Text(&url))];
    wire.command(0, &[Amf::Text("connect"), Amf::Number(1.0), Amf::Object(&object)]).await;
    let mut seen = Vec::new();
    let mut got = 0;
    while got < pictures {
        let message = wire.next().await.unwrap_or_else(|| panic!("closed after {} messages", seen.len()));
        got += usize::from(message.type_id == VIDEO);
        if message.type_id == COMMAND_AMF0
            && let Some((word, transaction, _)) = command(&message.payload)
            && word == "_result"
        {
            if transaction == 1.0 {
                wire.command(0, &[Amf::Text("createStream"), Amf::Number(2.0), Amf::Null]).await;
            } else if transaction == 2.0 {
                wire.command(1, &[Amf::Text("play"), Amf::Number(3.0), Amf::Null, Amf::Text(name)]).await;
            }
        }
        seen.push(message);
    }
    assert_eq!(wire.reader.stats().over_budget, 0);
    // What the server sent, for the fixtures: the app it was asked for says
    // which server it is.
    capture_as(if app == "cam" { "go2rtc-1.9.15-server" } else { "mediamtx-1.21.3-server" }, &wire.received);
    seen
}

/// The video of a player: it starts, and its pictures' times go forward.
/// (Without the sequence header, which MediaMTX 1.21.3 sends at time 0 before
/// pictures at the stream's own time.)
fn check_video(server: &str, seen: &[Message]) {
    let pictures = seen.iter().filter(|m| m.type_id == VIDEO && m.payload.get(1) != Some(&0));
    let times: Vec<u32> = pictures.map(|m| m.timestamp).collect();
    assert!(times.len() > 20, "{server}: {} pictures", times.len());
    assert!(times.windows(2).all(|w| w[1] >= w[0] && w[1] - w[0] < 1000), "{server}: {times:?}");
    assert!(seen.iter().any(|m| holds(&m.payload, "NetStream.Play.Start")), "{server}: no Play.Start");
}

/// The control messages a server sent before its first picture, for the table
/// of D86.
fn controls(seen: &[Message]) -> Vec<Control> {
    seen.iter().filter_map(|m| Control::parse(m.type_id, &m.payload)).collect()
}

/// The `streams:` line of go2rtc for a camera that is FFmpeg looping `file`.
fn exec_source(ff: &Path, file: &Path) -> String {
    let slashes = |p: &Path| p.display().to_string().replace('\\', "/");
    format!(
        "  cam: \"exec:{} -v error -re -stream_loop -1 -i {} -c copy -rtsp_transport tcp -f rtsp {{output}}\"\n",
        slashes(ff),
        slashes(file),
    )
}

/// Whether the server at `port` answers a `connect` written in a way the
/// specification allows: on chunk stream `id`, with a Window Acknowledgement
/// Size between its first chunk and the rest when `interleaved`.
async fn takes_connect(port: u16, id: u32, interleaved: bool) -> bool {
    let socket = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let start = |out: &mut Vec<u8>| ClientHandshake::plain(0, out).unwrap();
    let (mut wire, ..) = Wire::connect(socket, start).await;
    // Longer than a chunk of 128 bytes.
    let url = format!("rtmp://127.0.0.1:{port}/cam?pad={}", "x".repeat(100));
    let mut payload = Vec::new();
    for value in
        [Amf::Text("connect"), Amf::Number(1.0), Amf::Object(&[("app", Amf::Text("cam")), ("tcUrl", Amf::Text(&url))])]
    {
        common::amf(&mut payload, &value);
    }
    let connect =
        Message { chunk_stream_id: id, timestamp: 0, type_id: COMMAND_AMF0, stream_id: 0, payload: payload.into() };
    let mut bytes = Vec::new();
    ChunkWriter::default().write(&connect, &mut bytes).unwrap();
    if interleaved {
        let mut between = Vec::new();
        ChunkWriter::default().write(&Control::WindowAckSize(2_500_000).message(), &mut between).unwrap();
        // After the 12 header bytes and the first chunk.
        let rest = bytes.split_off(12 + 128);
        bytes.extend(between);
        bytes.extend(rest);
    }
    wire.raw(&bytes).await;
    let answer = async {
        while let Some(message) = wire.next().await {
            if message.type_id == COMMAND_AMF0 && command(&message.payload).is_some_and(|(n, ..)| n == "_result") {
                return true;
            }
        }
        false
    };
    tokio::time::timeout(Duration::from_secs(3), answer).await.unwrap_or(false)
}

/// What each reference takes of what the specification allows, as D86 states
/// it.
#[tokio::test(flavor = "multi_thread")]
async fn long_chunk_stream_ids_and_interleaving_at_the_references() {
    let (Some(go), Some(mtx)) = (go2rtc(), mediamtx()) else { return };
    let (_go, _, go_rtmp) = start_go2rtc(&go, "  cam: rtmp://127.0.0.1:9/none\n").await;
    let (_mtx, _, mtx_rtmp) = start_mediamtx(&mtx, "  all_others:\n").await;
    let mut answers = Vec::new();
    for port in [go_rtmp, mtx_rtmp] {
        for (id, interleaved) in [(3, false), (320, false), (3, true)] {
            answers.push(takes_connect(port, id, interleaved).await);
        }
    }
    // go2rtc: neither a chunk stream id of 64 or more nor a message cut by
    // another. MediaMTX: no such id either ("extended chunk stream IDs are not
    // supported (yet)"), but the cut message.
    assert_eq!(answers, [true, false, false, true, false, true]);
}

#[tokio::test(flavor = "multi_thread")]
async fn go2rtc_answers_the_plain_handshake_and_its_writer_is_read() {
    let (Some(go), Some(ff)) = (go2rtc(), ffmpeg()) else { return };
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("clip.flv");
    clip(&ff, &file).await;
    let (_server, _, rtmp) = start_go2rtc(&go, &exec_source(&ff, &file)).await;
    // go2rtc states version 0 and signs nothing.
    for scheme in Scheme::ALL {
        let (form, version) = answers_digest(rtmp, scheme).await;
        assert_eq!((form, version), (Form::Plain, vec![0; 4]));
    }
    let seen = play_from(rtmp, "cam", "", 30).await;
    check_video("go2rtc", &seen);
    eprintln!("go2rtc controls: {:?}", controls(&seen));
}

#[tokio::test(flavor = "multi_thread")]
async fn mediamtx_answers_the_handshake_and_its_writer_is_read() {
    let (Some(mtx), Some(ff)) = (mediamtx(), ffmpeg()) else { return };
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("clip.flv");
    clip(&ff, &file).await;
    let (_server, rtsp, rtmp) = start_mediamtx(&mtx, "  all_others:\n").await;
    let publish = format!("rtsp://127.0.0.1:{rtsp}/live/cam");
    let _publisher = tokio::process::Command::new(&ff)
        .args(["-v", "error", "-re", "-stream_loop", "-1", "-i"])
        .arg(&file)
        .args(["-c", "copy", "-rtsp_transport", "tcp", "-f", "rtsp", &publish])
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    wait_for_frames(&ff, &publish).await;
    for scheme in Scheme::ALL {
        let (form, version) = answers_digest(rtmp, scheme).await;
        assert_eq!((form, version), (Form::Plain, vec![0; 4]));
    }
    let seen = play_from(rtmp, "live", "cam", 30).await;
    check_video("MediaMTX", &seen);
    eprintln!("MediaMTX controls: {:?}", controls(&seen));
}

/// Waits until a reader of `url` gets pictures. The video alone is mapped:
/// where the sound is copied too, FFmpeg 7.1 goes on copying it after the last
/// picture asked for, and a live stream has no end.
async fn wait_for_frames(ff: &Path, url: &str) {
    let deadline = Instant::now() + common::TIMEOUT;
    let input = ["-v", "error", "-rtsp_transport", "tcp", "-i", url];
    let output = ["-map", "0:v", "-frames:v", "5", "-c", "copy", "-f", "null", "-"];
    let args = [&input[..], &output[..]].concat();
    while !run(ff, &args, common::TIMEOUT).await.0 {
        assert!(Instant::now() < deadline, "{url} never gave a picture");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// A live camera of RTMP made of the crate: every client that plays is sent the
/// clip over and over at its own pace, with the writer's compressed headers.
async fn camera(listener: TcpListener, media: Vec<Tag>) {
    loop {
        let (socket, _) = listener.accept().await.unwrap();
        let media = media.clone();
        tokio::spawn(async move {
            let (mut wire, _) = Wire::accept(socket).await;
            let (word, commands) = wire.welcome().await;
            assert_eq!(word, "play");
            capture(&commands, &wire.received);
            let start = tokio::time::Instant::now();
            for round in 0.. {
                for tag in &media {
                    let timestamp = round * 2000 + tag.timestamp;
                    tokio::time::sleep_until(start + Duration::from_millis(timestamp.into())).await;
                    // The sequence headers and the metadata once.
                    let header = tag.data.get(1) == Some(&0) || !matches!(tag.type_id, AUDIO | VIDEO);
                    if (round > 0 && header) || (tag.type_id == VIDEO && tag.data.get(1) == Some(&2)) {
                        continue;
                    }
                    let message = media_message(tag.type_id, timestamp, tag.data.clone());
                    if !wire.send(&message).await || !wire.drain() {
                        return;
                    }
                }
            }
        });
    }
}

/// The video packet times of three seconds of `url`, in the RTP clock.
async fn video_times(ff: &Path, url: &str) -> Vec<i64> {
    let args = [
        "-v",
        "error",
        "-rtsp_transport",
        "tcp",
        "-i",
        url,
        "-t",
        "3",
        "-map",
        "0:v",
        "-c",
        "copy",
        "-f",
        "framecrc",
        "-",
    ];
    let (ok, out, err) = run(ff, &args, common::TIMEOUT).await;
    assert!(ok, "reading {url}: {err}");
    out.lines().filter(|l| !l.starts_with('#')).map(|l| l.split(',').nth(2).unwrap().trim().parse().unwrap()).collect()
}

/// A few seconds of a 25-picture camera: pictures 40 ms (3600 ticks) apart. A
/// reader that misreads a compressed header gets other differences. (The three
/// seconds count from the first packet of the stream, so a reader that waits
/// for a keyframe gets fewer than 75.)
fn check_times(server: &str, times: &[i64]) {
    assert!(times.len() >= 40, "{server}: {} pictures in 3 s", times.len());
    let steps: Vec<i64> = times.windows(2).map(|w| w[1] - w[0]).collect();
    let right = steps.iter().filter(|&&s| (3500..=3700).contains(&s)).count();
    assert!(right * 10 >= steps.len() * 9, "{server}: {steps:?}");
}

async fn a_camera(ff: &Path) -> (u16, tokio::task::JoinHandle<()>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("clip.flv");
    clip(ff, &file).await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let task = tokio::spawn(camera(listener, tags(&std::fs::read(&file).unwrap())));
    (port, task, dir)
}

#[tokio::test(flavor = "multi_thread")]
async fn go2rtc_pulls_from_a_server_made_of_the_crate() {
    let (Some(go), Some(ff)) = (go2rtc(), ffmpeg()) else { return };
    let (port, task, _dir) = a_camera(&ff).await;
    let (_server, rtsp, _) = start_go2rtc(&go, &format!("  cam: rtmp://127.0.0.1:{port}/live/cam\n")).await;
    check_times("go2rtc", &video_times(&ff, &format!("rtsp://127.0.0.1:{rtsp}/cam")).await);
    task.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn mediamtx_pulls_from_a_server_made_of_the_crate() {
    let (Some(mtx), Some(ff)) = (mediamtx(), ffmpeg()) else { return };
    let (port, task, _dir) = a_camera(&ff).await;
    let path = format!("  cam:\n    source: rtmp://127.0.0.1:{port}/live/cam\n");
    let (_server, rtsp, _) = start_mediamtx(&mtx, &path).await;
    let url = format!("rtsp://127.0.0.1:{rtsp}/cam");
    wait_for_frames(&ff, &url).await;
    check_times("MediaMTX", &video_times(&ff, &url).await);
    task.abort();
}

/// go2rtc's `publish:` pushes a stream into a server made of the crate.
#[tokio::test(flavor = "multi_thread")]
async fn go2rtc_publishes_into_a_server_made_of_the_crate() {
    let (Some(go), Some(ff)) = (go2rtc(), ffmpeg()) else { return };
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("clip.flv");
    clip(&ff, &file).await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let config = format!("{}publish:\n  cam: rtmp://127.0.0.1:{port}/live/cam\n", exec_source(&ff, &file));
    let _server = start_go2rtc(&go, &config).await;
    let accept = tokio::time::timeout(common::TIMEOUT, listener.accept()).await.expect("go2rtc did not publish");
    let (mut wire, handshake) = Wire::accept(accept.unwrap().0).await;
    assert_eq!(handshake.form(), Form::Plain);
    let (word, _) = wire.welcome().await;
    assert_eq!(word, "publish");
    let mut times = Vec::new();
    while times.len() < 40 {
        let message = wire.next().await.expect("go2rtc closed");
        if message.type_id == VIDEO {
            times.push(message.timestamp);
        }
    }
    assert!(times.windows(2).all(|w| w[1] >= w[0] && w[1] - w[0] < 1000), "{times:?}");
    capture_as("go2rtc-1.9.15-publish", &wire.received);
}

/// With `OXRTC_RTMP_CAPTURE=<dir>`, writes what a real client sent, for the
/// fixtures.
fn capture_as(name: &str, received: &[u8]) {
    if let Some(dir) = std::env::var_os("OXRTC_RTMP_CAPTURE") {
        std::fs::write(Path::new(&dir).join(name), received).unwrap();
    }
}

/// With `OXRTC_RTMP_CAPTURE=<dir>`, writes what a real client sent, named by
/// its `flashVer`, for the fixtures.
fn capture(commands: &[Message], received: &[u8]) {
    let Some(dir) = std::env::var_os("OXRTC_RTMP_CAPTURE") else { return };
    let connect = commands.iter().find(|m| m.type_id == COMMAND_AMF0).unwrap();
    let who = if holds(&connect.payload, "FMSc") {
        "go2rtc-1.9.15-play"
    } else if holds(&connect.payload, "Lavf") {
        "ffmpeg-8-play"
    } else {
        "mediamtx-1.21.3-play"
    };
    std::fs::write(Path::new(&dir).join(who), received).unwrap();
}
