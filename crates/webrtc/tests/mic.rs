//! A page's microphone, end to end without a browser: a str0m client offers a
//! line it only sends on beside the lines it receives, the server answers,
//! and what the client says reaches the speaker's line in the core.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::*;
use oxrtc_core::talk_testing::{FakeSpeaker, SpeakerFixture};
use oxrtc_core::{
    BoxFuture, Codec, ConverterStats, Limits, Stream, TalkAdapter, TalkConverter, TalkError, TalkFormat, TalkFrame,
};
use oxrtc_webrtc::{MicOutcome, MicState};
use str0m::RtcConfig;
use str0m::media::MediaKind as RtcKind;

const SPACING: Duration = Duration::from_millis(20);

/// A client that sends Opus, A-law and mu-law and receives H.264 and Opus.
fn page() -> RtcConfig {
    browser(false).enable_pcma(true, false).enable_pcmu(true, false)
}

struct Rig {
    _hub: Arc<oxrtc_core::Hub>,
    server: oxrtc_webrtc::WebRtcServer,
    stream: Arc<Stream>,
    speaker: Arc<FakeSpeaker>,
}

/// A camera with a picture and sound and, as a source of its own, a speaker.
async fn rig(speaker_takes: Vec<TalkFormat>) -> Rig {
    let (params, video) = synthetic_h264();
    let factory = FakeFactory::default().with("cam", av_script(Codec::H264, params, video, false));
    let (hub, speakers) = speaker_hub(factory, Limits::default());
    let speaker = FakeSpeaker::new(speaker_takes);
    speakers.add("spk", speaker.clone());
    let stream = hub.upsert("cam", &["fake:cam", "speaker:spk"]).unwrap();
    let server = server(4, Duration::from_secs(10), WAIT).await;
    Rig { _hub: hub, server, stream, speaker }
}

fn pcma() -> TalkFormat {
    TalkFormat::new(Codec::Pcma, 8000, 1)
}

async fn connected(client: &mut MicClient) {
    assert_eq!(client.wait_for(WAIT, |e| *e == ClientEvent::Connected).await, Some(ClientEvent::Connected));
}

/// The `index`th media section of an SDP.
/// The offer's first line refused: it tags the bundle, so it keeps its port and
/// is inactive (a browser refuses an answer that gives the tag port 0).
fn assert_refused_tag(line: &str) {
    assert!(line.starts_with("m=audio 9 ") && line.contains("a=inactive"), "refused, inactive: {line}");
}

fn answer_line(sdp: &str, index: usize) -> String {
    let mut sections: Vec<String> = Vec::new();
    for line in sdp.split_inclusive('\n') {
        if line.starts_with("m=") {
            sections.push(String::new());
        }
        if let Some(last) = sections.last_mut() {
            last.push_str(line);
        }
    }
    sections.get(index).cloned().unwrap_or_else(|| panic!("no line {index} in the answer:\n{sdp}"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_a_page_says_in_g711_reaches_a_speaker_that_takes_it_untouched() {
    let rig = rig(vec![pcma()]).await;
    let mut client =
        connect_mic(&rig.server, rig.stream.clone(), page(), &[MIC, VIEW_VIDEO, VIEW_AUDIO]).await.unwrap();
    // The answer: the microphone's line takes the speaker's codec alone.
    let line = answer_line(&client.answered.sdp, 0);
    assert!(line.contains("a=recvonly") && line.contains("PCMA/8000"), "{line}");
    assert!(!line.contains("opus") && !line.contains("PCMU"), "one codec: {line}");
    assert!(!line.contains("a=msid") && !line.contains("a=ssrc"), "the microphone's line names no stream: {line}");
    assert!(matches!(client.answered.mic, Some(MicOutcome::Accepted { codec: Codec::Pcma, .. })));
    connected(&mut client).await;
    // A page that has not spoken holds no speaker.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(rig.speaker.sessions_started(), 0, "the speaker is opened at the first packet");
    client.say(Say::pcma(25, SPACING)).await;
    assert!(eventually(WAIT, || rig.speaker.received().len() >= 25).await, "{} frames", rig.speaker.received().len());
    let frames = rig.speaker.received();
    assert_eq!(rig.speaker.opened_formats(), vec![pcma()], "no conversion: the page's own G.711");
    let pts: Vec<i64> = frames.iter().take(5).map(|f| f.pts).collect();
    assert_eq!(pts, vec![0, 160, 320, 480, 640], "the page's clock from its first packet");
    assert!(frames.iter().all(|f| f.payload.len() == 160));
    // The line is a consumer of the stream, named for the page.
    let snapshot = rig.stream.snapshot();
    let talk = snapshot.consumers.iter().find(|c| c.kind.starts_with("talk/")).expect("a talk consumer");
    assert_eq!(talk.kind, "talk/webrtc");
    assert_eq!(talk.remote.as_deref(), Some(client.local.to_string().as_str()));
    // The viewer's lines are what they always were.
    let video = client.wait_for(WAIT, |e| matches!(e, ClientEvent::Media { kind: RtcKind::Video, .. })).await;
    assert!(video.is_some(), "the picture plays while the page talks");
    let viewer = answer_line(&client.answered.sdp, 2);
    assert!(viewer.contains("a=sendonly") && viewer.contains("a=msid"), "{viewer}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_line_is_closed_within_a_second_of_the_pages_leaving() {
    let rig = rig(vec![pcma()]).await;
    let mut client =
        connect_mic(&rig.server, rig.stream.clone(), page(), &[MIC, VIEW_VIDEO, VIEW_AUDIO]).await.unwrap();
    connected(&mut client).await;
    client.say(Say::pcma(500, SPACING)).await;
    assert!(eventually(WAIT, || rig.speaker.sessions_open() == 1).await);
    client.hang_up().await;
    assert!(eventually(Duration::from_secs(1), || rig.speaker.sessions_open() == 0).await, "the speaker is free");
    assert!(
        eventually(Duration::from_secs(1), || rig.stream.snapshot().consumers.is_empty()).await,
        "no consumer is left: {:?}",
        rig.stream.snapshot().consumers
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stream_with_no_speaker_refuses_the_line_and_says_why_and_the_viewer_plays() {
    let (params, video) = synthetic_h264();
    let hub = hub(FakeFactory::default().with("cam", av_script(Codec::H264, params, video, false)));
    let stream = hub.upsert("cam", &["fake:cam"]).unwrap();
    let server = server(4, Duration::from_secs(10), WAIT).await;
    let mut client = connect_mic(&server, stream, page(), &[MIC, VIEW_VIDEO, VIEW_AUDIO]).await.unwrap();
    let line = answer_line(&client.answered.sdp, 0);
    assert_refused_tag(&line);
    let Some(MicOutcome::Refused(reason)) = &client.answered.mic else { panic!("{:?}", client.answered.mic) };
    assert!(reason.starts_with("no speaker"), "{reason}");
    connected(&mut client).await;
    assert!(client.wait_for(WAIT, |e| matches!(e, ClientEvent::Media { kind: RtcKind::Video, .. })).await.is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codec_the_speaker_cannot_take_and_no_adapter_to_turn_it_is_refused_with_both_lists() {
    let rig = rig(vec![TalkFormat::new(Codec::Aac, 16000, 1)]).await;
    let client = connect_mic(&rig.server, rig.stream.clone(), page(), &[MIC, VIEW_VIDEO, VIEW_AUDIO]).await.unwrap();
    let Some(MicOutcome::Refused(reason)) = &client.answered.mic else { panic!("{:?}", client.answered.mic) };
    assert!(reason.starts_with("no codec in common"), "{reason}");
    assert!(reason.contains("opus/48000/2") && reason.contains("aac/16000"), "{reason}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_switched_off_microphone_is_refused_with_the_reason_it_was_given() {
    let (params, video) = synthetic_h264();
    let factory = FakeFactory::default().with("cam", av_script(Codec::H264, params, video, false));
    let (hub, speakers) = speaker_hub(factory, Limits::default());
    speakers.add("spk", FakeSpeaker::new(vec![pcma()]));
    let stream = hub.upsert("cam", &["fake:cam", "speaker:spk"]).unwrap();
    let config = oxrtc_webrtc::WebRtcConfig {
        listen: "127.0.0.1:0".parse().unwrap(),
        microphone_off: Some("microphones are switched off (webrtc.allow_microphone)".to_owned()),
        ..oxrtc_webrtc::WebRtcConfig::default()
    };
    let server = oxrtc_webrtc::WebRtcServer::bind(config, oxrtc_core::CancellationToken::new()).await.unwrap();
    let client = connect_mic(&server, stream, page(), &[MIC, VIEW_VIDEO, VIEW_AUDIO]).await.unwrap();
    let Some(MicOutcome::Refused(reason)) = &client.answered.mic else { panic!("{:?}", client.answered.mic) };
    assert_eq!(reason, "microphones are switched off (webrtc.allow_microphone)");
    assert_refused_tag(&answer_line(&client.answered.sdp, 0));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_microphone_alone_is_answered_and_reaches_the_speaker() {
    let rig = rig(vec![pcma()]).await;
    let mut client = connect_mic(&rig.server, rig.stream.clone(), page(), &[MIC]).await.unwrap();
    connected(&mut client).await;
    client.say(Say::pcma(10, SPACING)).await;
    assert!(eventually(WAIT, || rig.speaker.received().len() >= 10).await);
    let consumers = rig.stream.snapshot().consumers;
    assert!(consumers.iter().all(|c| c.kind.starts_with("talk/")), "no viewer: {consumers:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_microphone_alone_with_no_speaker_is_refused_whole() {
    let (params, video) = synthetic_h264();
    let hub = hub(FakeFactory::default().with("cam", av_script(Codec::H264, params, video, false)));
    let stream = hub.upsert("cam", &["fake:cam"]).unwrap();
    let server = server(4, Duration::from_secs(10), WAIT).await;
    let Err(error) = connect_mic(&server, stream, page(), &[MIC]).await else { panic!("answered") };
    assert!(error.to_string().contains("no speaker"), "{error}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_that_sends_faster_than_real_time_loses_the_excess() {
    let rig = rig(vec![pcma()]).await;
    let mut client =
        connect_mic(&rig.server, rig.stream.clone(), page(), &[MIC, VIEW_VIDEO, VIEW_AUDIO]).await.unwrap();
    connected(&mut client).await;
    // 10 s of sound in half a second.
    client.say(Say::pcma(500, Duration::from_millis(1))).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let got = rig.speaker.received().len();
    assert!((40..=125).contains(&got), "a burst of a second and twice real time, not 500: {got}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_microphone_and_a_camera_line_are_refused() {
    let rig = rig(vec![pcma()]).await;
    let lines = [MIC, VIEW_VIDEO, MIC, Line { kind: RtcKind::Video, direction: str0m::media::Direction::SendOnly }];
    let mut client = connect_mic(&rig.server, rig.stream.clone(), page(), &lines).await.unwrap();
    assert!(answer_line(&client.answered.sdp, 0).starts_with("m=audio 9 "), "the first microphone is taken");
    assert!(answer_line(&client.answered.sdp, 2).starts_with("m=audio 0 "), "the second is not");
    assert!(answer_line(&client.answered.sdp, 3).starts_with("m=video 0 "), "nor a camera");
    connected(&mut client).await;
    client.say(Say::pcma(10, SPACING)).await;
    assert!(eventually(WAIT, || rig.speaker.received().len() >= 10).await);
}

// ---------------------------------------------------------------- the adapter

/// A stand-in for the hub's adapter: Opus into G.711, its frames kept as they
/// are but for a mark, so that a test sees which sound reached the speaker.
struct Marked {
    queue: std::collections::VecDeque<TalkFrame>,
    wake: Arc<tokio::sync::Notify>,
}

impl TalkConverter for Marked {
    fn push(&mut self, frame: TalkFrame, _now: tokio::time::Instant) -> Result<(), TalkError> {
        let mut payload = frame.payload.to_vec();
        payload.insert(0, 0xAA);
        self.queue.push_back(TalkFrame { payload: payload.into(), ..frame });
        self.wake.notify_one();
        Ok(())
    }

    fn next(&mut self) -> BoxFuture<'_, Result<TalkFrame, TalkError>> {
        Box::pin(async move {
            loop {
                if let Some(frame) = self.queue.pop_front() {
                    return Ok(frame);
                }
                self.wake.notified().await;
            }
        })
    }

    fn stats(&self) -> ConverterStats {
        ConverterStats::default()
    }
}

struct OpusToG711;

impl TalkAdapter for OpusToG711 {
    fn accepts(&self, input: &TalkFormat, speaker: &TalkFormat) -> bool {
        input.codec == Codec::Opus && matches!(speaker.codec, Codec::Pcma | Codec::Pcmu)
    }

    fn converter(&self, input: &TalkFormat, speaker: &TalkFormat) -> Result<Box<dyn TalkConverter>, TalkError> {
        if !self.accepts(input, speaker) {
            return Err(TalkError::Unsupported("not this pair".into()));
        }
        Ok(Box::new(Marked { queue: Default::default(), wake: Arc::new(tokio::sync::Notify::new()) }))
    }
}

async fn state_is(client: &mut MicClient, within: Duration, want: impl Fn(&MicState) -> bool) -> Option<MicState> {
    let Some(MicOutcome::Accepted { state, .. }) = client.answered.mic.as_mut() else { panic!("no microphone state") };
    let deadline = tokio::time::Instant::now() + within;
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
async fn opus_reaches_a_camera_that_takes_only_g711_through_the_adapter() {
    let rig = rig(vec![pcma()]).await;
    assert!(rig._hub.set_talk_adapter(Arc::new(OpusToG711)));
    // A page that sends Opus alone: go2rtc answers "codecs not matched".
    let mut client =
        connect_mic(&rig.server, rig.stream.clone(), browser(false), &[MIC, VIEW_VIDEO, VIEW_AUDIO]).await.unwrap();
    let line = answer_line(&client.answered.sdp, 0);
    assert!(line.contains("a=recvonly") && line.contains("opus/48000/2") && !line.contains("PCMA"), "{line}");
    assert!(matches!(client.answered.mic, Some(MicOutcome::Accepted { codec: Codec::Opus, .. })));
    connected(&mut client).await;
    client.say(Say::opus(10, SPACING)).await;
    assert!(eventually(WAIT, || rig.speaker.received().len() >= 10).await, "{} frames", rig.speaker.received().len());
    let frames = rig.speaker.received();
    assert!(frames.iter().all(|f| f.payload.first() == Some(&0xAA)), "the adapter's sound reached the speaker");
    assert_eq!(rig.speaker.opened_formats(), vec![pcma()], "the line is the speaker's own format");
    let pts: Vec<i64> = frames.iter().take(3).map(|f| f.pts).collect();
    assert_eq!(pts, vec![0, 960, 1920], "the page's clock reached the adapter");
    let active = state_is(&mut client, WAIT, |s| matches!(s, MicState::Active { .. })).await;
    assert_eq!(active, Some(MicState::Active { speaker: "pcma/8000".to_owned() }));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn opus_to_a_speaker_that_takes_opus_is_passed_through() {
    let rig = rig(vec![TalkFormat::new(Codec::Opus, 48000, 2)]).await;
    let mut client =
        connect_mic(&rig.server, rig.stream.clone(), browser(false), &[MIC, VIEW_VIDEO, VIEW_AUDIO]).await.unwrap();
    connected(&mut client).await;
    client.say(Say::opus(10, SPACING)).await;
    assert!(eventually(WAIT, || rig.speaker.received().len() >= 10).await);
    assert!(
        rig.speaker.received().iter().all(|f| f.payload.as_ref() == [0xf8, 0xff, 0xfe]),
        "the page's packets, untouched"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_is_told_when_the_speaker_cannot_be_opened_and_its_viewer_goes_on() {
    let rig = rig(vec![pcma()]).await;
    assert!(rig.speaker.fail_next_open(TalkError::Auth));
    let mut client =
        connect_mic(&rig.server, rig.stream.clone(), page(), &[MIC, VIEW_VIDEO, VIEW_AUDIO]).await.unwrap();
    connected(&mut client).await;
    assert_eq!(state_is(&mut client, WAIT, |s| *s == MicState::Waiting).await, Some(MicState::Waiting));
    client.say(Say::pcma(5, SPACING)).await;
    let told = state_is(&mut client, WAIT, |s| matches!(s, MicState::Unavailable { .. })).await;
    assert_eq!(told, Some(MicState::Unavailable { reason: "authentication refused".to_owned() }));
    assert!(client.wait_for(WAIT, |e| matches!(e, ClientEvent::Media { kind: RtcKind::Video, .. })).await.is_some());
    assert!(rig.speaker.received().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_page_takes_the_speaker_over_and_the_first_is_told() {
    let rig = rig(vec![pcma()]).await;
    let mut first = connect_mic(&rig.server, rig.stream.clone(), page(), &[MIC, VIEW_VIDEO, VIEW_AUDIO]).await.unwrap();
    connected(&mut first).await;
    first.say(Say::pcma(500, SPACING)).await;
    assert!(eventually(WAIT, || rig.speaker.received().len() >= 5).await);
    let mut second =
        connect_mic(&rig.server, rig.stream.clone(), page(), &[MIC, VIEW_VIDEO, VIEW_AUDIO]).await.unwrap();
    connected(&mut second).await;
    second.say(Say::pcma(50, SPACING)).await;
    let told = state_is(&mut first, WAIT, |s| matches!(s, MicState::Ended { .. })).await;
    assert_eq!(told, Some(MicState::Ended { reason: "taken over by a newer line".to_owned() }));
    assert!(state_is(&mut second, WAIT, |s| matches!(s, MicState::Active { .. })).await.is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_line_that_sends_and_receives_carries_the_microphone_when_no_line_only_sends() {
    let rig = rig(vec![pcma()]).await;
    let both = Line { kind: RtcKind::Audio, direction: str0m::media::Direction::SendRecv };
    let mut client = connect_mic(&rig.server, rig.stream.clone(), page(), &[VIEW_VIDEO, both]).await.unwrap();
    // The viewer's own line: still answered with the sound it receives, and
    // its codec list is not cut to the microphone's.
    let line = answer_line(&client.answered.sdp, 1);
    assert!(line.starts_with("m=audio 9 ") && line.contains("a=sendrecv"), "{line}");
    assert!(matches!(client.answered.mic, Some(MicOutcome::Accepted { .. })));
    connected(&mut client).await;
    client.say(Say::pcma(10, SPACING)).await;
    assert!(eventually(WAIT, || rig.speaker.received().len() >= 10).await, "{} frames", rig.speaker.received().len());
    assert_eq!(rig.speaker.opened_formats(), vec![pcma()]);
}
