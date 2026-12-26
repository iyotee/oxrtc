//! The back channel with retina, the ONVIF client library oxrtc's own RTSP
//! source is made of, as the real client of the server (F12D2): its `Require`
//! on `DESCRIBE`, `SETUP` and `PLAY`, its interleaved RTP and its RTCP, against
//! the in-memory speaker of the harness. The whole chain to a camera (retina,
//! this server, `open_talk`, the RTSP talker, the fixture) is F12A3's to close.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::time::Duration;

use bytes::Bytes;
use common::config;
use common::speakers::{pcma, serve, serve_with};
use futures_util::SinkExt;
use oxrtc_core::talk_testing::{FakeSpeaker, SpeakerFixture, eventually};
use oxrtc_core::{Codec, Limits, TalkFormat};
use oxrtc_rtsp_server::RtspServerConfig;
use retina::client::{PlayOptions, Session, SessionOptions, SetupOptions};
use retina::rtp::SendingPacket;
use url::Url;

async fn describe(url: &str) -> Result<Session<retina::client::Described>, retina::Error> {
    Session::describe(Url::parse(url).unwrap(), SessionOptions::default().backchannel(true)).await
}

fn sending(session: &Session<retina::client::Described>) -> Vec<usize> {
    session
        .streams()
        .iter()
        .enumerate()
        .filter(|(_, s)| s.direction() == retina::client::StreamDirection::Sending)
        .map(|(i, _)| i)
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn retina_talks_through_the_server_to_the_speaker() {
    let speaker = FakeSpeaker::new(vec![pcma()]);
    let (server, hub) = serve(&speaker).await;
    let mut session = describe(&server.url("cam")).await.unwrap();
    let lines = sending(&session);
    assert_eq!(lines.len(), 1, "{:?}", session.streams().len());
    let line = lines[0];
    assert_eq!(session.streams()[line].encoding_name(), "pcma");
    assert_eq!(session.streams()[line].clock_rate_hz(), 8000);
    session.setup(line, SetupOptions::default()).await.unwrap();
    let mut session = session.play(PlayOptions::default()).await.unwrap();
    // Nothing yet at the camera: the line opens with the first packet.
    assert_eq!(speaker.sessions_started(), 0);
    for i in 0..50u32 {
        session.send(SendingPacket::new(line, i * 160, Bytes::from(vec![i as u8; 160]))).await.unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        eventually(Duration::from_secs(5), || speaker.received().len() == 50).await,
        "{}",
        speaker.received().len()
    );
    let got = speaker.received();
    for (i, frame) in got.iter().enumerate() {
        assert_eq!(frame.payload.len(), 160);
        assert_eq!(frame.payload[0] as usize, i);
        // Retina starts the clock at a random offset: what counts is that it advances by 160.
        assert_eq!(frame.pts - got[0].pts, i as i64 * 160);
    }
    assert_eq!(speaker.opened_formats(), vec![pcma()]);
    assert_eq!(hub.get("cam").unwrap().snapshot().consumers.iter().filter(|c| c.kind == "talk/rtsp").count(), 1);
    // Dropping the session sends TEARDOWN: the camera's session closes within a second.
    drop(session);
    assert!(eventually(Duration::from_secs(2), || speaker.sessions_open() == 0).await, "the speaker's session stayed");
}

#[tokio::test(flavor = "multi_thread")]
async fn retina_picks_the_format_it_wants_among_the_lines() {
    let speaker = FakeSpeaker::new(vec![pcma(), TalkFormat::new(Codec::Pcmu, 8000, 1)]);
    let (server, _hub) = serve(&speaker).await;
    let mut session = describe(&server.url("cam")).await.unwrap();
    let lines = sending(&session);
    assert_eq!(lines.len(), 2);
    let pcmu = lines.iter().copied().find(|i| session.streams()[*i].encoding_name() == "pcmu").unwrap();
    session.setup(pcmu, SetupOptions::default()).await.unwrap();
    let mut session = session.play(PlayOptions::default()).await.unwrap();
    for i in 0..5u32 {
        session.send(SendingPacket::new(pcmu, i * 160, Bytes::from(vec![0x55; 160]))).await.unwrap();
    }
    assert!(eventually(Duration::from_secs(5), || speaker.received().len() == 5).await);
    assert_eq!(speaker.opened_formats(), vec![TalkFormat::new(Codec::Pcmu, 8000, 1)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stream_without_a_speaker_has_no_sending_line_for_retina() {
    let speaker = FakeSpeaker::without_speaker();
    let (server, _hub) = serve(&speaker).await;
    let session = describe(&server.url("cam")).await.unwrap();
    assert!(sending(&session).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn with_talk_off_retina_is_told_551_and_says_the_backchannel_is_why() {
    let speaker = FakeSpeaker::new(vec![pcma()]);
    let off = RtspServerConfig { allow_talk: false, ..config() };
    let (server, _hub) = serve_with(&speaker, off, Limits::default()).await;
    let error = match describe(&server.url("cam")).await {
        Ok(_) => panic!("described with the back channel off"),
        Err(error) => error,
    };
    assert_eq!(error.status_code(), Some(551), "{error}");
    assert!(error.to_string().contains("backchannel"), "{error}");
    // As the specification has it, the client may try again without it.
    let plain = Session::describe(Url::parse(&server.url("cam")).unwrap(), SessionOptions::default()).await.unwrap();
    assert!(plain.streams().iter().all(|s| s.direction() == retina::client::StreamDirection::Receiving));
    assert_eq!(speaker.probes(), 0);
}
