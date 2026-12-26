//! The back channel of the RTSP server (F12D2): an ONVIF client that talks to
//! the speaker of a camera behind oxrtc, against in-memory speakers and the
//! raw client of the harness. The real clients (retina, go2rtc) are in
//! `talk_clients.rs`.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{Answer, Client, Clip, Factory, Running, config, start};
use oxrtc_core::talk_testing::{FakeSpeaker, SpeakerFactory, SpeakerFixture, eventually};
use oxrtc_core::{Codec, Drivers, Hub, Limits, TalkError, TalkFormat, Talker};
use oxrtc_rtsp_server::{ReadAuth, RtspServerConfig};
use tokio::io::AsyncWriteExt;

const REQUIRE: &str = "Require: www.onvif.org/ver20/backchannel";

fn pcma() -> TalkFormat {
    TalkFormat::new(Codec::Pcma, 8000, 1)
}

/// A hub with stream `cam` (a clip and a speaker) and stream `mute` (a clip, no speaker).
fn world(speaker: &Arc<FakeSpeaker>, limits: Limits) -> Arc<Hub> {
    let clips = Arc::new(Factory::default());
    clips.clip("cam", Clip::synthetic());
    let speakers = Arc::new(SpeakerFactory::default());
    speakers.add("cam", speaker.clone() as Arc<dyn Talker>);
    let mut drivers = Drivers::new();
    drivers.register(clips);
    drivers.register(speakers);
    let hub = Hub::new(
        drivers,
        Limits {
            idle_grace: Duration::from_millis(300),
            probe_timeout: Duration::from_secs(3),
            connect_timeout: Duration::from_secs(5),
            stall_timeout: Duration::from_secs(5),
            ..limits
        },
    );
    hub.upsert("cam", &["clip:cam", "speaker:cam"]).unwrap();
    hub.upsert("mute", &["clip:cam"]).unwrap();
    hub
}

async fn serve(speaker: &Arc<FakeSpeaker>) -> (Running, Arc<Hub>) {
    serve_with(speaker, config(), Limits::default()).await
}

async fn serve_with(speaker: &Arc<FakeSpeaker>, config: RtspServerConfig, limits: Limits) -> (Running, Arc<Hub>) {
    let hub = world(speaker, limits);
    (start(hub.clone(), config).await, hub)
}

fn rtp(seq: u16, timestamp: u32, marker: bool, pt: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = vec![0x80, pt | if marker { 0x80 } else { 0 }];
    out.extend_from_slice(&seq.to_be_bytes());
    out.extend_from_slice(&timestamp.to_be_bytes());
    out.extend_from_slice(&0x1234_5678u32.to_be_bytes());
    out.extend_from_slice(payload);
    out
}

async fn send(client: &mut Client, channel: u8, packet: &[u8]) {
    let mut frame = vec![b'$', channel];
    frame.extend_from_slice(&u16::try_from(packet.len()).unwrap().to_be_bytes());
    frame.extend_from_slice(packet);
    client.stream.write_all(&frame).await.unwrap();
}

/// DESCRIBE with the standard header; the answer.
async fn describe(client: &mut Client, server: &Running, path: &str, headers: &[&str]) -> Answer {
    client.request("DESCRIBE", &server.url(path), headers, "").await.unwrap()
}

/// DESCRIBE, SETUP of the back channel line (`trackID=2`) on channels 4-5, PLAY. The session id.
async fn talk_to(client: &mut Client, server: &Running) -> String {
    let answer = describe(client, server, "cam", &[REQUIRE]).await;
    assert_eq!(answer.status, 200, "{}", answer.head);
    let url = server.url("cam/trackID=2");
    let setup =
        client.request("SETUP", &url, &[REQUIRE, "Transport: RTP/AVP/TCP;unicast;interleaved=4-5"], "").await.unwrap();
    assert_eq!(setup.status, 200, "{}", setup.head);
    assert!(setup.header("Transport").unwrap().contains("interleaved=4-5"), "{}", setup.head);
    let session = setup.header("Session").unwrap();
    let session = session.split(';').next().unwrap().to_owned();
    let play =
        client.request("PLAY", &server.url("cam"), &[REQUIRE, &format!("Session: {session}")], "").await.unwrap();
    assert_eq!(play.status, 200, "{}", play.head);
    session
}

#[tokio::test(flavor = "multi_thread")]
async fn the_standard_header_gets_the_speaker_as_a_sendonly_line() {
    let speaker = FakeSpeaker::new(vec![pcma()]);
    let (server, _hub) = serve(&speaker).await;
    let mut client = Client::connect(server.addr).await;
    let answer = describe(&mut client, &server, "cam", &[REQUIRE]).await;
    assert_eq!(answer.status, 200);
    assert_eq!(answer.body.matches("m=audio").count(), 2, "{}", answer.body);
    let tail = &answer.body[answer.body.rfind("m=audio").unwrap()..];
    assert!(tail.contains("a=rtpmap:8 PCMA/8000") && tail.contains("a=sendonly"), "{tail}");
    assert!(tail.contains("a=control:trackID=2"), "{tail}");
}

#[tokio::test(flavor = "multi_thread")]
async fn go2rtcs_query_gets_it_too_and_no_ask_gets_none() {
    let speaker = FakeSpeaker::new(vec![pcma()]);
    let (server, _hub) = serve(&speaker).await;
    let mut client = Client::connect(server.addr).await;
    let asked = describe(&mut client, &server, "cam?backchannel=1", &[]).await;
    assert!(asked.body.contains("a=sendonly"), "{}", asked.body);
    let plain = describe(&mut client, &server, "cam", &[]).await;
    assert!(!plain.body.contains("a=sendonly"), "{}", plain.body);
    assert_eq!(plain.body.matches("m=audio").count(), 1);
    // A plain description probes nothing: the speaker was asked once, for the first.
    assert_eq!(speaker.probes(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stream_without_a_speaker_is_described_as_before() {
    let speaker = FakeSpeaker::new(vec![pcma()]);
    let (server, _hub) = serve(&speaker).await;
    let mut client = Client::connect(server.addr).await;
    let answer = describe(&mut client, &server, "mute", &[REQUIRE]).await;
    assert_eq!(answer.status, 200);
    assert!(!answer.body.contains("sendonly"));
    let none = FakeSpeaker::without_speaker();
    let (server, _hub) = serve(&none).await;
    let mut client = Client::connect(server.addr).await;
    let answer = describe(&mut client, &server, "cam", &[REQUIRE]).await;
    assert_eq!(answer.status, 200);
    assert!(!answer.body.contains("sendonly"), "{}", answer.body);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_clients_packets_reach_the_speaker_in_order_with_their_clock_and_marker() {
    let speaker = FakeSpeaker::new(vec![pcma()]);
    let (server, hub) = serve(&speaker).await;
    let mut client = Client::connect(server.addr).await;
    talk_to(&mut client, &server).await;
    // Nothing opens before the first packet.
    assert_eq!(speaker.sessions_started(), 0);
    for i in 0..30u16 {
        let payload = vec![i as u8; 160];
        send(&mut client, 4, &rtp(i, 1000 + u32::from(i) * 160, i == 0, 8, &payload)).await;
    }
    assert!(
        eventually(Duration::from_secs(5), || speaker.received().len() == 30).await,
        "{}",
        speaker.received().len()
    );
    let got = speaker.received();
    for (i, frame) in got.iter().enumerate() {
        assert_eq!(frame.payload[0] as usize, i);
        assert_eq!(frame.payload.len(), 160);
        assert_eq!(frame.pts, 1000 + i as i64 * 160);
        assert_eq!(frame.marker, i == 0);
    }
    assert_eq!(speaker.opened_formats(), vec![pcma()]);
    // The line is listed as a consumer of kind talk/rtsp, with the client's address.
    let listed = hub.get("cam").unwrap().snapshot();
    let line = listed.consumers.iter().find(|c| c.kind == "talk/rtsp").expect("a talk consumer");
    assert!(line.remote.as_deref().is_some_and(|r| r.starts_with("127.0.0.1:")), "{:?}", line.remote);
    assert_eq!(line.talk.as_ref().unwrap().input, "pcma/8000");
}

#[tokio::test(flavor = "multi_thread")]
async fn teardown_and_a_closed_connection_end_the_line_within_a_second() {
    let speaker = FakeSpeaker::new(vec![pcma()]);
    let (server, hub) = serve(&speaker).await;
    let mut client = Client::connect(server.addr).await;
    let session = talk_to(&mut client, &server).await;
    send(&mut client, 4, &rtp(0, 0, false, 8, &[1; 160])).await;
    assert!(eventually(Duration::from_secs(5), || speaker.sessions_open() == 1).await);
    let bye = client.request("TEARDOWN", &server.url("cam"), &[&format!("Session: {session}")], "").await.unwrap();
    assert_eq!(bye.status, 200);
    assert!(eventually(Duration::from_secs(1), || speaker.sessions_open() == 0).await, "the speaker's session stayed");
    let listed = hub.get("cam").unwrap().snapshot();
    assert!(listed.consumers.iter().all(|c| !c.kind.starts_with("talk")));
    // The same by closing the socket.
    let mut second = Client::connect(server.addr).await;
    talk_to(&mut second, &server).await;
    send(&mut second, 4, &rtp(0, 0, false, 8, &[1; 160])).await;
    assert!(eventually(Duration::from_secs(5), || speaker.sessions_open() == 1).await);
    drop(second);
    assert!(eventually(Duration::from_secs(1), || speaker.sessions_open() == 0).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_arrives_before_play_on_another_channel_or_in_another_format_is_not_sent() {
    let speaker = FakeSpeaker::new(vec![pcma()]);
    let (server, _hub) = serve(&speaker).await;
    let mut client = Client::connect(server.addr).await;
    let answer = describe(&mut client, &server, "cam", &[REQUIRE]).await;
    assert_eq!(answer.status, 200);
    let setup = client
        .request("SETUP", &server.url("cam/trackID=2"), &["Transport: RTP/AVP/TCP;unicast;interleaved=4-5"], "")
        .await
        .unwrap();
    assert_eq!(setup.status, 200);
    // Before PLAY.
    send(&mut client, 4, &rtp(0, 0, false, 8, &[9; 160])).await;
    let session = setup.header("Session").unwrap().split(';').next().unwrap().to_owned();
    let play = client.request("PLAY", &server.url("cam"), &[&format!("Session: {session}")], "").await.unwrap();
    assert_eq!(play.status, 200);
    assert!(play.header("RTP-Info").is_none(), "{}", play.head);
    send(&mut client, 6, &rtp(1, 160, false, 8, &[9; 160])).await; // a channel no line uses
    send(&mut client, 5, &rtp(2, 320, false, 8, &[9; 160])).await; // RTCP's
    send(&mut client, 4, &rtp(3, 480, false, 0, &[9; 160])).await; // PCMU, not what was set up
    send(&mut client, 4, &[0x40, 8, 0, 0]).await; // not RTP
    send(&mut client, 4, &rtp(4, 640, false, 8, &[7; 160])).await;
    assert!(eventually(Duration::from_secs(5), || !speaker.received().is_empty()).await);
    tokio::time::sleep(Duration::from_millis(200)).await;
    let got = speaker.received();
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(got[0].payload[0], 7);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_line_is_refused_a_repeat_is_a_bad_request_and_udp_alone_is_461() {
    let speaker = FakeSpeaker::new(vec![pcma(), TalkFormat::new(Codec::Pcmu, 8000, 1)]);
    let (server, _hub) = serve(&speaker).await;
    let mut client = Client::connect(server.addr).await;
    let answer = describe(&mut client, &server, "cam", &[REQUIRE]).await;
    assert_eq!(answer.body.matches("a=sendonly").count(), 2, "{}", answer.body);
    let udp = client
        .request("SETUP", &server.url("cam/trackID=2"), &["Transport: RTP/AVP;unicast;client_port=5000-5001"], "")
        .await
        .unwrap();
    assert_eq!(udp.status, 461, "{}", udp.head);
    let tcp = "Transport: RTP/AVP/TCP;unicast;interleaved=4-5";
    assert_eq!(client.request("SETUP", &server.url("cam/trackID=2"), &[tcp], "").await.unwrap().status, 200);
    assert_eq!(client.request("SETUP", &server.url("cam/trackID=2"), &[tcp], "").await.unwrap().status, 400);
    let other = "Transport: RTP/AVP/TCP;unicast;interleaved=6-7";
    assert_eq!(client.request("SETUP", &server.url("cam/trackID=3"), &[other], "").await.unwrap().status, 453);
    // Channels the reading tracks hold cannot be asked for.
    let mut again = Client::connect(server.addr).await;
    describe(&mut again, &server, "cam", &[REQUIRE]).await;
    let video = "Transport: RTP/AVP/TCP;unicast;interleaved=0-1";
    assert_eq!(again.request("SETUP", &server.url("cam/trackID=0"), &[video], "").await.unwrap().status, 200);
    let clash = again.request("SETUP", &server.url("cam/trackID=2"), &[video], "").await.unwrap();
    assert_eq!(clash.status, 400);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_requirement_this_server_does_not_know_is_551_and_names_it() {
    let speaker = FakeSpeaker::new(vec![pcma()]);
    let (server, _hub) = serve(&speaker).await;
    let mut client = Client::connect(server.addr).await;
    for method in ["DESCRIBE", "SETUP", "PLAY"] {
        let url = if method == "SETUP" { server.url("cam/trackID=0") } else { server.url("cam") };
        let answer = client.request(method, &url, &["Require: implicit-play, www.example.org/x"], "").await.unwrap();
        assert_eq!(answer.status, 551, "{method}: {}", answer.head);
        assert_eq!(answer.header("Unsupported").as_deref(), Some("implicit-play,www.example.org/x"));
    }
    // What is not read as a tag is never written back as it came.
    let answer = client.request("DESCRIBE", &server.url("cam"), &["Require: a\"b<c>"], "").await.unwrap();
    assert_eq!(answer.status, 551);
    assert_eq!(answer.header("Unsupported").as_deref(), Some("a?b?c?"));
    // The connection still works, and the tag the server knows is served beside one it does not.
    assert_eq!(describe(&mut client, &server, "cam", &[REQUIRE]).await.status, 200);
}

#[tokio::test(flavor = "multi_thread")]
async fn with_talk_off_the_tag_is_unknown_and_the_query_is_ignored() {
    let speaker = FakeSpeaker::new(vec![pcma()]);
    let off = RtspServerConfig { allow_talk: false, ..config() };
    let (server, _hub) = serve_with(&speaker, off, Limits::default()).await;
    let mut client = Client::connect(server.addr).await;
    let answer = describe(&mut client, &server, "cam", &[REQUIRE]).await;
    assert_eq!(answer.status, 551);
    assert_eq!(answer.header("Unsupported").as_deref(), Some("www.onvif.org/ver20/backchannel"));
    let query = describe(&mut client, &server, "cam?backchannel=1", &[]).await;
    assert_eq!(query.status, 200);
    assert!(!query.body.contains("sendonly"));
    assert_eq!(speaker.probes(), 0, "a server with talk off asked the camera");
    // The hub's own switch (talk.max_lines: 0) is the same.
    let mut limits = Limits::default();
    limits.talk.max_total = 0;
    let (server, _hub) = serve_with(&speaker, config(), limits).await;
    let mut client = Client::connect(server.addr).await;
    assert_eq!(describe(&mut client, &server, "cam", &[REQUIRE]).await.status, 551);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_credential_of_reading_is_asked_for_talking_too() {
    let speaker = FakeSpeaker::new(vec![pcma()]);
    let secured = RtspServerConfig { auth: Some(ReadAuth::new("u", "p")), ..config() };
    let (server, _hub) = serve_with(&speaker, secured, Limits::default()).await;
    let mut client = Client::connect(server.addr).await;
    let answer = describe(&mut client, &server, "cam", &[REQUIRE]).await;
    assert_eq!(answer.status, 401, "{}", answer.head);
    assert_eq!(speaker.probes(), 0, "the camera was asked before the client was known");
    // Nothing of the line without a DESCRIBE that passed: SETUP is refused as well.
    let setup = client
        .request("SETUP", &server.url("cam/trackID=2"), &["Transport: RTP/AVP/TCP;unicast;interleaved=4-5"], "")
        .await
        .unwrap();
    assert!(setup.status == 401 || setup.status == 455, "{}", setup.head);
    assert_eq!(speaker.sessions_started(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_speaker_that_cannot_be_opened_closes_the_connection() {
    let speaker = FakeSpeaker::new(vec![pcma()]);
    let (server, _hub) = serve(&speaker).await;
    let mut client = Client::connect(server.addr).await;
    talk_to(&mut client, &server).await;
    assert!(speaker.fail_next_open(TalkError::Unreachable("down".into())));
    send(&mut client, 4, &rtp(0, 0, false, 8, &[1; 160])).await;
    assert!(client.closed_within(Duration::from_secs(5)).await, "the connection stayed open");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_speaker_that_hangs_up_closes_the_connection() {
    let speaker = FakeSpeaker::new(vec![pcma()]);
    let (server, _hub) = serve(&speaker).await;
    let mut client = Client::connect(server.addr).await;
    talk_to(&mut client, &server).await;
    send(&mut client, 4, &rtp(0, 0, false, 8, &[1; 160])).await;
    assert!(eventually(Duration::from_secs(5), || speaker.sessions_open() == 1).await);
    assert!(speaker.hang_up());
    assert!(client.closed_within(Duration::from_secs(5)).await, "the connection stayed open");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_newer_talker_replaces_the_older_which_loses_its_connection() {
    let speaker = FakeSpeaker::new(vec![pcma()]);
    let (server, _hub) = serve(&speaker).await;
    let mut first = Client::connect(server.addr).await;
    talk_to(&mut first, &server).await;
    send(&mut first, 4, &rtp(0, 0, false, 8, &[1; 160])).await;
    assert!(eventually(Duration::from_secs(5), || speaker.received().len() == 1).await);
    let mut second = Client::connect(server.addr).await;
    talk_to(&mut second, &server).await;
    send(&mut second, 4, &rtp(0, 0, false, 8, &[2; 160])).await;
    assert!(first.closed_within(Duration::from_secs(5)).await, "the replaced talker kept its connection");
    assert!(eventually(Duration::from_secs(5), || speaker.received().len() == 2).await);
    assert_eq!(speaker.received()[1].payload[0], 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_that_sends_faster_than_real_time_is_cut_to_the_cap() {
    let speaker = FakeSpeaker::new(vec![pcma()]);
    let (server, _hub) = serve(&speaker).await;
    let mut client = Client::connect(server.addr).await;
    talk_to(&mut client, &server).await;
    // 40 seconds of sound sent at once.
    for i in 0..2000u32 {
        send(&mut client, 4, &rtp(i as u16, i * 160, false, 8, &[3; 160])).await;
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    let n = speaker.received().len();
    assert!((40..=120).contains(&n), "{n} frames of 2000 passed the cap");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_that_says_nothing_after_play_opens_no_line() {
    let speaker = FakeSpeaker::new(vec![pcma()]);
    let (server, hub) = serve(&speaker).await;
    let mut client = Client::connect(server.addr).await;
    talk_to(&mut client, &server).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(speaker.sessions_started(), 0);
    assert!(hub.get("cam").unwrap().snapshot().consumers.iter().all(|c| !c.kind.starts_with("talk")));
}
