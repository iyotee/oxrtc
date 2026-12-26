//! The server session of SRV2 on a real socket, driven by real clients: FFmpeg
//! 8.0.1 publishing and playing, go2rtc 1.9.15 publishing, MediaMTX 1.21.3
//! pulling. The tap here is the `ServerSession` plus a socket and an
//! `answer yes` policy: what it says is what a listener will say (SRV3).
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::time::Duration;

use common::media::{Tag, clip, framecrc, tags};
use common::peers::tools::{ffmpeg, run};
use common::peers::{go2rtc, mediamtx, start_go2rtc, start_mediamtx};
use common::{Wire, media_message};
use oxrtc_flv::amf::{AmfValue, Limits, read_items};
use oxrtc_rtmp::message::{AUDIO, COMMAND_AMF0, VIDEO};
use oxrtc_rtmp::{Action, CloseReason, Event, Message, PlayStart, ServerSession, SessionConfig};
use tokio::net::TcpListener;

/// A connection served by a `ServerSession` that accepts every publish and
/// every play.
struct Served {
    wire: Wire,
    session: ServerSession,
    events: Vec<Event>,
    /// Every command or data message sent to the client.
    said: Vec<Vec<AmfValue>>,
    closed: Option<CloseReason>,
}

impl Served {
    async fn accept(listener: &TcpListener) -> Self {
        let accept = tokio::time::timeout(common::TIMEOUT, listener.accept()).await.expect("nobody connected");
        let (wire, _) = Wire::accept(accept.unwrap().0).await;
        Self {
            wire,
            session: ServerSession::new(SessionConfig::default()),
            events: Vec::new(),
            said: Vec::new(),
            closed: None,
        }
    }

    async fn apply(&mut self, actions: Vec<Action>) {
        let mut queue = std::collections::VecDeque::from(actions);
        while let Some(action) = queue.pop_front() {
            match action {
                Action::Send(message) => {
                    if matches!(message.type_id, COMMAND_AMF0 | 18) {
                        self.said.push(read_items(&message.payload, &Limits::default()).unwrap());
                    }
                    self.wire.send(&message).await;
                }
                Action::SetChunkSize(size) => {
                    let mut out = Vec::new();
                    self.wire.writer.set_chunk_size(size, &mut out).unwrap();
                    self.wire.raw(&out).await;
                }
                Action::Event(event) => {
                    match &event {
                        Event::Publish { stream_id, .. } => queue.extend(self.session.publish_started(*stream_id)),
                        Event::Play { stream_id, .. } => queue.extend(self.session.play_started(*stream_id)),
                        _ => {}
                    }
                    self.events.push(event);
                }
                Action::Close(reason) => self.closed = Some(reason),
            }
        }
    }

    /// One message of the client through the session; false once it closed.
    async fn step(&mut self) -> bool {
        let Some((message, used)) = self.wire.next_counted().await else {
            return false;
        };
        let acks = self.session.received(used);
        self.apply(acks).await;
        let actions = self.session.on_message(message);
        self.apply(actions).await;
        self.closed.is_none()
    }

    /// Serves until the client closes, or `done` says an event is the last.
    async fn serve(&mut self, done: impl Fn(&[Event]) -> bool) {
        while self.step().await {
            if done(&self.events) {
                return;
            }
        }
    }

    /// The names (and the codes of the `onStatus` ones) said so far.
    fn said_names(&self) -> Vec<String> {
        self.said
            .iter()
            .map(|v| {
                let name = v[0].as_str().unwrap().to_owned();
                match v.get(3).and_then(|i| i.get("code")).and_then(AmfValue::as_str) {
                    Some(code) if name == "onStatus" => code.to_owned(),
                    _ => name,
                }
            })
            .collect()
    }
}

fn videos(events: &[Event]) -> usize {
    events.iter().filter(|e| matches!(e, Event::Media { kind: oxrtc_rtmp::session::MediaKind::Video, .. })).count()
}

fn media_of(events: &[Event]) -> Vec<Tag> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Media { kind, timestamp, payload, .. } => Some(Tag {
                type_id: if *kind == oxrtc_rtmp::session::MediaKind::Audio { AUDIO } else { VIDEO },
                timestamp: *timestamp,
                data: payload.clone(),
            }),
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn ffmpeg_publishes_through_the_session_and_every_tag_arrives_as_an_event() {
    let Some(ff) = ffmpeg() else { return };
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("clip.flv");
    clip(&ff, &file).await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("rtmp://127.0.0.1:{}/live/cam?pass=hunter2", listener.local_addr().unwrap().port());
    let server = tokio::spawn(async move {
        let mut served = Served::accept(&listener).await;
        served.serve(|_| false).await;
        served
    });
    let args = ["-v", "error", "-i", file.to_str().unwrap(), "-c", "copy", "-f", "flv", &url];
    let (ok, _, err) = run(&ff, &args, Duration::from_secs(60)).await;
    assert!(ok, "FFmpeg refused what the session said: {err}");
    let mut served = server.await.unwrap();

    // FFmpeg's commands, in its order, answered as FMS answers them.
    assert_eq!(
        served.said_names(),
        [
            "_result",
            "_result",
            "onFCPublish",
            "_result",
            "NetStream.Publish.Start",
            "onFCUnpublish",
            "NetStream.Unpublish.Success"
        ]
    );
    let [Event::Connected(info), Event::Publish { stream_id, target, .. }, ..] = &served.events[..] else {
        panic!("{:?}", served.events.iter().take(3).collect::<Vec<_>>());
    };
    assert!(info.flash_ver.starts_with("FMLE/3.0"), "{}", info.flash_ver);
    assert_eq!((info.app.as_str(), *stream_id), ("live", 1));
    assert_eq!(target.candidates, ["live/cam", "live", "cam"]);
    assert_eq!(target.pass.as_deref(), Some("hunter2"));
    assert_eq!(target.query, "");
    // The metadata, once, and every tag of the file as a media event, in order.
    let meta: Vec<_> = served
        .events
        .iter()
        .filter_map(|e| if let Event::Metadata { name, values, .. } = e { Some((name, values)) } else { None })
        .collect();
    assert_eq!(meta.len(), 1);
    assert_eq!(meta[0].0, "onMetaData");
    assert!(meta[0].1[0].get("width").is_some());
    let sent: Vec<Tag> = tags(&std::fs::read(&file).unwrap())
        .into_iter()
        .filter(|t| matches!(t.type_id, AUDIO | VIDEO) && !(t.type_id == VIDEO && t.data.get(1) == Some(&2)))
        .collect();
    let got: Vec<Tag> =
        media_of(&served.events).into_iter().filter(|t| !(t.type_id == VIDEO && t.data.get(1) == Some(&2))).collect();
    assert!(sent.len() > 100);
    assert_eq!(got, sent);
    assert!(served.events.iter().any(|e| matches!(e, Event::Stopped { stream_id: 1, .. })));
    assert_eq!(served.session.stats().media_dropped, 0);
    assert!(served.session.finish().is_empty(), "nothing left held");
}

#[tokio::test(flavor = "multi_thread")]
async fn ffmpeg_plays_through_the_session_and_gets_the_tags_we_send() {
    let Some(ff) = ffmpeg() else { return };
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("clip.flv");
    clip(&ff, &file).await;
    let all = tags(&std::fs::read(&file).unwrap());
    let expected = framecrc(&ff, file.to_str().unwrap()).await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("rtmp://127.0.0.1:{}/live/cam", listener.local_addr().unwrap().port());
    let server = tokio::spawn(async move {
        let mut served = Served::accept(&listener).await;
        served.serve(|events| events.iter().any(|e| matches!(e, Event::Play { .. }))).await;
        for tag in all {
            assert!(served.wire.send(&media_message(tag.type_id, tag.timestamp, tag.data)).await);
            served.wire.drain();
        }
        let end = served.session.stream_ended(1);
        served.apply(end).await;
        served.serve(|_| false).await;
        served
    });
    let packets = framecrc(&ff, &url).await;
    assert_eq!(packets, expected, "FFmpeg read other packets than the file holds");
    let served = server.await.unwrap();
    assert_eq!(
        served.said_names(),
        [
            "_result",
            "_result",
            "_result",
            "NetStream.Play.Reset",
            "NetStream.Play.Start",
            "|RtmpSampleAccess",
            "NetStream.Data.Start",
            "NetStream.Play.PublishNotify",
            "NetStream.Play.UnpublishNotify"
        ]
    );
    let Some(Event::Play { target, start, .. }) = served.events.iter().find(|e| matches!(e, Event::Play { .. })) else {
        panic!()
    };
    assert_eq!(
        (target.candidates.as_slice(), *start),
        (["live/cam".to_owned(), "live".to_owned(), "cam".to_owned()].as_slice(), PlayStart::Any)
    );
}

/// The `streams:` line of go2rtc for a camera that is FFmpeg looping `file`.
fn exec_source(ff: &std::path::Path, file: &std::path::Path) -> String {
    let slashes = |p: &std::path::Path| p.display().to_string().replace('\\', "/");
    format!(
        "  cam: \"exec:{} -v error -re -stream_loop -1 -i {} -c copy -rtsp_transport tcp -f rtsp {{output}}\"\n",
        slashes(ff),
        slashes(file),
    )
}

/// go2rtc's `publish:` pushes into the session: it waits for no
/// `onFCPublish`, sends its metadata as `@setDataFrame` and starts at once.
#[tokio::test(flavor = "multi_thread")]
async fn go2rtc_publishes_through_the_session() {
    let (Some(go), Some(ff)) = (go2rtc(), ffmpeg()) else { return };
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("clip.flv");
    clip(&ff, &file).await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let config = format!("{}publish:\n  cam: rtmp://127.0.0.1:{port}/live/cam\n", exec_source(&ff, &file));
    let _server = start_go2rtc(&go, &config).await;
    let mut served = Served::accept(&listener).await;
    served.serve(|events| videos(events) >= 40).await;
    let Some(Event::Connected(info)) = served.events.first() else { panic!() };
    assert_eq!(info.flash_ver, "FMLE/3.0 (compatible; FMSc/1.0)");
    assert!(
        served.events.iter().any(|e| matches!(e, Event::Publish { target, .. } if target.candidates[0] == "live/cam"))
    );
    assert!(served.said_names().contains(&"NetStream.Publish.Start".to_owned()), "{:?}", served.said_names());
    assert_eq!(served.session.stats().media_dropped, 0);
    let times: Vec<u32> = media_of(&served.events).iter().filter(|t| t.type_id == VIDEO).map(|t| t.timestamp).collect();
    assert!(times.windows(2).all(|w| w[1] >= w[0] && w[1] - w[0] < 1000), "{times:?}");
}

/// MediaMTX's `source: rtmp://` pulls from the session: it plays with the
/// `flashVer` of a Flash player and `getStreamLength` first.
#[tokio::test(flavor = "multi_thread")]
async fn mediamtx_plays_through_the_session() {
    let (Some(mtx), Some(ff)) = (mediamtx(), ffmpeg()) else { return };
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("clip.flv");
    clip(&ff, &file).await;
    let all = tags(&std::fs::read(&file).unwrap());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (_server, rtsp, _) =
        start_mediamtx(&mtx, &format!("  cam:\n    source: rtmp://127.0.0.1:{port}/live/cam\n")).await;
    let mut served = Served::accept(&listener).await;
    served.serve(|events| events.iter().any(|e| matches!(e, Event::Play { .. }))).await;
    // The picture goes on as long as MediaMTX reads.
    let writer = async {
        for round in 0u32.. {
            for tag in &all {
                if (round > 0 && tag.data.get(1) == Some(&0)) || !matches!(tag.type_id, AUDIO | VIDEO) {
                    continue;
                }
                let message = media_message(tag.type_id, round * 2000 + tag.timestamp, tag.data.clone());
                if !served.wire.send(&message).await || !served.wire.drain() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
    };
    let url = format!("rtsp://127.0.0.1:{rtsp}/cam");
    let args = [
        "-v",
        "error",
        "-rtsp_transport",
        "tcp",
        "-i",
        &url,
        "-map",
        "0:v",
        "-frames:v",
        "5",
        "-c",
        "copy",
        "-f",
        "null",
        "-",
    ];
    let read = async {
        let deadline = std::time::Instant::now() + common::TIMEOUT;
        while !run(&ff, &args, common::TIMEOUT).await.0 {
            assert!(std::time::Instant::now() < deadline, "MediaMTX never gave a picture");
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    };
    tokio::select! { () = writer => panic!("MediaMTX stopped reading"), () = read => {} }
    let names = served.said_names();
    assert_eq!(names[..2], ["_result", "_result"], "{names:?}");
    assert!(names.contains(&"NetStream.Play.Start".to_owned()), "{names:?}");
}

/// The `onStatus` codes of what a reference server sent a player (the captured
/// `-server` fixtures of D86).
fn reference_codes(name: &str) -> Vec<String> {
    let path = format!("{}/tests/fixtures/{name}.bin", env!("CARGO_MANIFEST_DIR"));
    let data = std::fs::read(path).unwrap();
    let mut handshake = oxrtc_rtmp::ClientHandshake::plain(0, &mut Vec::new()).unwrap();
    let used = handshake.advance(&data, &mut Vec::new()).unwrap();
    let mut reader = oxrtc_rtmp::ChunkReader::new(oxrtc_rtmp::ChunkLimits::default());
    let mut input = bytes::BytesMut::from(&data[used..]);
    let mut codes = Vec::new();
    while let Some(message) = reader.read(&mut input).unwrap() {
        if message.type_id != COMMAND_AMF0 {
            continue;
        }
        let values = read_items(&message.payload, &Limits::default()).unwrap();
        if values[0].as_str() == Some("onStatus") {
            codes.push(values[3].get("code").and_then(AmfValue::as_str).unwrap().to_owned());
        }
    }
    codes
}

/// What the session says a player is at least what go2rtc 1.9.15 and MediaMTX
/// 1.21.3 say, in their order (D204's table): the statuses of both are in ours.
#[test]
fn a_player_is_told_every_status_the_references_tell_it() {
    let mut session = ServerSession::new(SessionConfig::default());
    let object = AmfValue::object([("app", "cam".into()), ("flashVer", "LNX 9,0,124,2".into())]);
    let mut said = Vec::new();
    let ask = |session: &mut ServerSession, stream_id: u32, values: &[AmfValue]| {
        let payload = oxrtc_flv::amf::write_items(values).unwrap();
        let message =
            Message { chunk_stream_id: 3, timestamp: 0, type_id: COMMAND_AMF0, stream_id, payload: payload.into() };
        session.on_message(message)
    };
    ask(&mut session, 0, &["connect".into(), 1.0.into(), object]);
    ask(&mut session, 0, &["createStream".into(), 2.0.into(), AmfValue::Null]);
    ask(&mut session, 1, &["play".into(), 3.0.into(), AmfValue::Null, "".into()]);
    for action in session.play_started(1) {
        if let Action::Send(message) = action
            && message.type_id == COMMAND_AMF0
        {
            let values = read_items(&message.payload, &Limits::default()).unwrap();
            if let Some(code) = values.get(3).and_then(|i| i.get("code")).and_then(AmfValue::as_str) {
                said.push(code.to_owned());
            }
        }
    }
    for reference in ["go2rtc-1.9.15-server", "mediamtx-1.21.3-server"] {
        let theirs = reference_codes(reference);
        assert!(!theirs.is_empty(), "{reference}");
        let at: Vec<_> = theirs.iter().map(|code| said.iter().position(|ours| ours == code)).collect();
        assert!(at.iter().all(Option::is_some), "{reference} says {theirs:?}, the session {said:?}");
        let order: Vec<_> = at.into_iter().flatten().collect();
        let mut sorted = order.clone();
        sorted.sort_unstable();
        assert_eq!(order, sorted, "{reference}'s order is not ours");
    }
}
