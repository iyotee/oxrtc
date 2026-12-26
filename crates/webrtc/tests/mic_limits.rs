//! What bounds a page's microphone beyond the codec: the number of pages one
//! address may have talking (`talk.max_per_ip`, F12B2) and the reason a
//! caller gives to switch the line off for one offer (`api.allow_talk`).
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::*;
use oxrtc_core::talk_testing::FakeSpeaker;
use oxrtc_core::{Codec, Limits, Stream, TalkFormat};
use oxrtc_webrtc::{MicOutcome, MicState, WebRtcConfig, WebRtcServer};
use str0m::RtcConfig;

const SPACING: Duration = Duration::from_millis(20);

fn page() -> RtcConfig {
    browser(false).enable_pcma(true, false).enable_pcmu(true, false)
}

struct Rig {
    _hub: Arc<oxrtc_core::Hub>,
    server: WebRtcServer,
    stream: Arc<Stream>,
    speaker: Arc<FakeSpeaker>,
}

/// A camera with a speaker, and a server that lets `per_ip` pages of one
/// address talk at once.
async fn rig(per_ip: usize) -> Rig {
    let (params, video) = synthetic_h264();
    let factory = FakeFactory::default().with("cam", av_script(Codec::H264, params, video, false));
    let (hub, speakers) = speaker_hub(factory, Limits::default());
    let speaker = FakeSpeaker::new(vec![TalkFormat::new(Codec::Pcma, 8000, 1)]);
    speakers.add("spk", speaker.clone());
    let stream = hub.upsert("cam", &["fake:cam", "speaker:spk"]).unwrap();
    let config = WebRtcConfig {
        listen: "127.0.0.1:0".parse().unwrap(),
        microphone_max_per_ip: per_ip,
        ..WebRtcConfig::default()
    };
    let server = WebRtcServer::bind(config, oxrtc_core::CancellationToken::new()).await.unwrap();
    Rig { _hub: hub, server, stream, speaker }
}

async fn state_is(client: &mut MicClient, want: impl Fn(&MicState) -> bool) -> Option<MicState> {
    let Some(MicOutcome::Accepted { state, .. }) = client.answered.mic.as_mut() else { panic!("no microphone state") };
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let now = state.borrow_and_update().clone();
        if want(&now) {
            return Some(now);
        }
        if tokio::time::timeout_at(deadline, state.changed()).await.is_err() {
            return None;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_page_of_one_address_is_told_there_are_too_many_microphones_and_a_page_that_left_frees_its_place() {
    let rig = rig(1).await;
    let mut first = connect_mic(&rig.server, rig.stream.clone(), page(), &[MIC]).await.unwrap();
    let mut second = connect_mic(&rig.server, rig.stream.clone(), page(), &[MIC]).await.unwrap();
    // Both lines are answered: the place is taken with the first packet.
    assert!(matches!(first.answered.mic, Some(MicOutcome::Accepted { .. })));
    assert!(matches!(second.answered.mic, Some(MicOutcome::Accepted { .. })));
    assert!(first.wait_for(WAIT, |e| *e == ClientEvent::Connected).await.is_some());
    assert!(second.wait_for(WAIT, |e| *e == ClientEvent::Connected).await.is_some());

    first.say(Say::pcma(10, SPACING)).await;
    assert!(state_is(&mut first, |s| matches!(s, MicState::Active { .. })).await.is_some());
    second.say(Say::pcma(10, SPACING)).await;
    let told = state_is(&mut second, |s| matches!(s, MicState::Unavailable { .. })).await;
    assert_eq!(
        told,
        Some(MicState::Unavailable { reason: "too many microphones from your address (talk.max_per_ip 1)".to_owned() })
    );
    assert_eq!(rig.speaker.opens(), 1, "the second page never reached the speaker");

    // The first page hangs up: its place is free for a third.
    first.hang_up().await;
    assert!(eventually(WAIT, || rig.stream.snapshot().consumers.iter().all(|c| !c.kind.starts_with("talk/"))).await);
    let mut third = connect_mic(&rig.server, rig.stream.clone(), page(), &[MIC]).await.unwrap();
    assert!(third.wait_for(WAIT, |e| *e == ClientEvent::Connected).await.is_some());
    third.say(Say::pcma(10, SPACING)).await;
    assert!(state_is(&mut third, |s| matches!(s, MicState::Active { .. })).await.is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_that_never_speaks_takes_no_place() {
    let rig = rig(1).await;
    let _silent = connect_mic(&rig.server, rig.stream.clone(), page(), &[MIC]).await.unwrap();
    let mut talker = connect_mic(&rig.server, rig.stream.clone(), page(), &[MIC]).await.unwrap();
    assert!(talker.wait_for(WAIT, |e| *e == ClientEvent::Connected).await.is_some());
    talker.say(Say::pcma(10, SPACING)).await;
    assert!(state_is(&mut talker, |s| matches!(s, MicState::Active { .. })).await.is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_callers_reason_refuses_the_line_and_the_viewer_is_answered_as_without_it() {
    let rig = rig(2).await;
    let reason = "talking is switched off (api.allow_talk)";
    let mut client =
        connect_mic_with(&rig.server, rig.stream.clone(), page(), &[MIC, VIEW_VIDEO, VIEW_AUDIO], Some(reason))
            .await
            .unwrap();
    let Some(MicOutcome::Refused(said)) = &client.answered.mic else { panic!("{:?}", client.answered.mic) };
    assert_eq!(said, reason);
    assert!(client.wait_for(WAIT, |e| *e == ClientEvent::Connected).await.is_some());
    assert!(client.wait_for(WAIT, |e| matches!(e, ClientEvent::Media { .. })).await.is_some(), "the viewer plays");
    assert_eq!(rig.speaker.opens(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_talking_page_is_listed_as_talk_webrtc_with_its_address() {
    let rig = rig(2).await;
    let mut client = connect_mic(&rig.server, rig.stream.clone(), page(), &[MIC]).await.unwrap();
    assert!(client.wait_for(WAIT, |e| *e == ClientEvent::Connected).await.is_some());
    client.say(Say::pcma(10, SPACING)).await;
    assert!(state_is(&mut client, |s| matches!(s, MicState::Active { .. })).await.is_some());
    let consumers = rig.stream.snapshot().consumers;
    let line = consumers.iter().find(|c| c.kind == "talk/webrtc").unwrap_or_else(|| panic!("{consumers:?}"));
    assert_eq!(line.remote.as_deref(), Some(client.local.to_string().as_str()), "the page's address");
}
