//! Two-way audio in the core, end to end on in-memory speakers and virtual time.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use bytes::Bytes;
use common::{FakeFactory, Script, hub_with, limits};
use oxrtc_core::info::TalkState;
use oxrtc_core::talk_testing::{FakeSpeaker, SpeakerFixture, conformance, eventually, frames};
use oxrtc_core::{
    BoxFuture, Codec, ConsumerTag, ConverterStats, Hub, Limits, TalkAdapter, TalkConverter, TalkError, TalkFormat,
    TalkFrame, TalkKind, TalkSendError, TalkTakeover, TalkWant,
};
use tokio::sync::Notify;
use tokio::time::Instant;

fn pcma() -> TalkFormat {
    TalkFormat::new(Codec::Pcma, 8000, 1)
}
fn pcmu() -> TalkFormat {
    TalkFormat::new(Codec::Pcmu, 8000, 1)
}
fn opus() -> TalkFormat {
    TalkFormat::new(Codec::Opus, 48_000, 2)
}
fn tag() -> ConsumerTag {
    ConsumerTag::new("test")
}
fn live(format: TalkFormat) -> TalkWant {
    TalkWant::live(vec![format])
}

/// A hub with one stream per name: each a video source with a speaker.
fn hub_of(speakers: &[(&str, Arc<FakeSpeaker>)], limits: Limits) -> Arc<Hub> {
    let factory = Arc::new(FakeFactory::default());
    for (name, speaker) in speakers {
        factory.add_talker(name, Script::video(Codec::H264, Script::gop(5)), speaker.clone());
    }
    let hub = hub_with(factory, limits);
    for (name, _) in speakers {
        hub.upsert(name, &[format!("fake:{name}")]).unwrap();
    }
    hub
}

#[tokio::test(start_paused = true)]
async fn the_fake_speaker_passes_the_conformance_suite() {
    conformance(|| FakeSpeaker::new(vec![pcma().with_ptime(20), pcmu()]) as Arc<dyn SpeakerFixture>).await;
}

#[tokio::test(start_paused = true)]
async fn a_line_opens_on_a_speaker_beside_viewers_without_touching_the_source() {
    let speaker = FakeSpeaker::new(vec![pcma()]);
    let factory = Arc::new(FakeFactory::default());
    let fake = factory.add_talker("cam", Script::video(Codec::H264, Script::gop(500)), speaker.clone());
    let hub = hub_with(factory, limits());
    let stream = hub.upsert("cam", &["fake:cam"]).unwrap();
    let _viewer = stream.subscribe(&oxrtc_core::Want::all(), tag()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(fake.runs(), 1);
    let handle = stream.open_talk(live(pcma()), tag().with_remote("10.0.0.5:4000")).await.unwrap();
    handle.send(frames(&pcma(), 1).remove(0)).unwrap();
    assert!(eventually(Duration::from_secs(1), || speaker.received().len() == 1).await);
    assert_eq!(fake.runs(), 1, "talking does not reconnect the camera's reading session");
    assert_eq!(fake.active(), 1);
    drop(handle);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(fake.runs(), 1);
}

#[tokio::test(start_paused = true)]
async fn the_first_source_in_the_streams_order_that_has_a_speaker_wins() {
    let (a, b) = (FakeSpeaker::new(vec![pcma()]), FakeSpeaker::new(vec![pcma()]));
    let factory = Arc::new(FakeFactory::default());
    factory.add("video", Script::video(Codec::H264, Script::gop(5)));
    factory.add_talker("a", Script::video(Codec::H264, Script::gop(5)), a.clone());
    factory.add_talker("b", Script::video(Codec::H264, Script::gop(5)), b.clone());
    let hub = hub_with(factory, limits());
    let stream = hub.upsert("s", &["fake:video", "fake:a", "fake:b"]).unwrap();
    assert_eq!(stream.talkers().iter().map(|t| t.index).collect::<Vec<_>>(), vec![1, 2]);
    let handle = stream.open_talk(live(pcma()), tag()).await.unwrap();
    handle.send(frames(&pcma(), 1).remove(0)).unwrap();
    assert!(eventually(Duration::from_secs(1), || a.received().len() == 1).await);
    assert_eq!(b.opens(), 0, "the second speaker was not opened");
    assert_eq!(handle.source(), "fake:a");
}

#[tokio::test(start_paused = true)]
async fn a_source_that_cannot_be_reached_is_passed_over_for_the_next() {
    let (a, b) = (FakeSpeaker::new(vec![pcma()]), FakeSpeaker::new(vec![pcma()]));
    a.fail_next_open(TalkError::Unreachable("down".into()));
    let factory = Arc::new(FakeFactory::default());
    factory.add_talker("a", Script::video(Codec::H264, Script::gop(5)), a.clone());
    factory.add_talker("b", Script::video(Codec::H264, Script::gop(5)), b.clone());
    let hub = hub_with(factory, limits());
    let stream = hub.upsert("s", &["fake:a", "fake:b"]).unwrap();
    let handle = stream.open_talk(live(pcma()), tag()).await.unwrap();
    assert_eq!(handle.source(), "fake:b");
    assert_eq!(hub.talk_lines(), 1);
}

#[tokio::test(start_paused = true)]
async fn when_no_source_opens_the_error_that_says_most_is_returned() {
    let (a, b) = (FakeSpeaker::new(vec![pcma()]), FakeSpeaker::new(vec![pcma()]));
    a.fail_next_open(TalkError::Unreachable("down".into()));
    b.fail_next_open(TalkError::Auth);
    let factory = Arc::new(FakeFactory::default());
    factory.add_talker("a", Script::video(Codec::H264, Script::gop(5)), a);
    factory.add_talker("b", Script::video(Codec::H264, Script::gop(5)), b);
    let hub = hub_with(factory, limits());
    let stream = hub.upsert("s", &["fake:a", "fake:b"]).unwrap();
    assert_eq!(stream.open_talk(live(pcma()), tag()).await.unwrap_err(), TalkError::Auth);
    assert_eq!(hub.talk_lines(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_stream_with_no_speaker_says_so() {
    let factory = Arc::new(FakeFactory::default());
    factory.add("plain", Script::video(Codec::H264, Script::gop(5)));
    let hub = hub_with(factory, limits());
    let stream = hub.upsert("plain", &["fake:plain"]).unwrap();
    assert!(matches!(stream.open_talk(live(pcma()), tag()).await, Err(TalkError::NoSpeaker(_))));
    assert!(stream.talk_formats(oxrtc_core::CancellationToken::new()).await.is_empty());
    assert!(stream.snapshot().sources[0].talk.is_none(), "a source with no talker shows no speaker");
}

#[tokio::test(start_paused = true)]
async fn a_camera_with_no_backchannel_is_remembered_for_the_negative_cache() {
    let speaker = FakeSpeaker::without_speaker();
    let hub = hub_of(&[("cam", speaker.clone())], limits());
    let stream = hub.get("cam").unwrap();
    for _ in 0..5 {
        assert!(matches!(stream.open_talk(live(pcma()), tag()).await, Err(TalkError::NoSpeaker(_))));
    }
    assert_eq!(speaker.probes(), 1, "asked once, then answered from the cache");
    let shown = stream.snapshot().sources[0].talk.clone().unwrap();
    assert!(shown.probed);
    assert!(shown.formats.is_empty());
    assert!(shown.reason.unwrap().contains("no speaker"));
    tokio::time::sleep(Duration::from_secs(9 * 60)).await;
    let _ = stream.open_talk(live(pcma()), tag()).await;
    assert_eq!(speaker.probes(), 1, "still inside the negative cache");
    tokio::time::sleep(Duration::from_secs(2 * 60)).await;
    speaker.set_formats(Ok(vec![pcma()]));
    assert!(
        stream.open_talk(live(pcma()), tag()).await.is_ok(),
        "past it the camera is asked again, and now has a speaker"
    );
    assert_eq!(speaker.probes(), 2);
}

#[tokio::test(start_paused = true)]
async fn the_formats_are_remembered_for_the_probe_cache_then_asked_again() {
    let speaker = FakeSpeaker::new(vec![pcma(), pcmu()]);
    let hub = hub_of(&[("cam", speaker.clone())], limits());
    let stream = hub.get("cam").unwrap();
    let cancel = oxrtc_core::CancellationToken::new();
    let first = stream.talk_formats(cancel.clone()).await;
    assert_eq!(first[0].formats.as_ref().unwrap().len(), 2);
    assert_eq!(first[0].index, 0);
    assert_eq!(first[0].source, "fake:cam");
    stream.talk_formats(cancel.clone()).await;
    assert_eq!(speaker.probes(), 1);
    tokio::time::sleep(Duration::from_secs(61)).await;
    stream.talk_formats(cancel).await;
    assert_eq!(speaker.probes(), 2, "past the probe cache the speaker is asked again");
}

#[tokio::test(start_paused = true)]
async fn a_probe_that_fails_for_a_reason_other_than_no_speaker_is_not_remembered() {
    let speaker = FakeSpeaker::new(vec![pcma()]);
    speaker.set_formats(Err(TalkError::Unreachable("no route".into())));
    let hub = hub_of(&[("cam", speaker.clone())], limits());
    let stream = hub.get("cam").unwrap();
    for _ in 0..3 {
        assert!(matches!(stream.open_talk(live(pcma()), tag()).await, Err(TalkError::Unreachable(_))));
    }
    assert_eq!(speaker.probes(), 3);
    assert!(!stream.snapshot().sources[0].talk.clone().unwrap().probed);
}

#[tokio::test(start_paused = true)]
async fn a_probe_that_never_answers_is_abandoned_at_the_open_timeout() {
    let speaker = FakeSpeaker::new(vec![pcma()]);
    speaker.set_probe_delay(Duration::from_secs(3600));
    let hub = hub_of(&[("cam", speaker)], limits());
    let stream = hub.get("cam").unwrap();
    let start = Instant::now();
    let error = stream.open_talk(live(pcma()), tag()).await.unwrap_err();
    assert!(matches!(error, TalkError::TimedOut(_)), "{error:?}");
    assert_eq!(start.elapsed(), Duration::from_secs(10));
}

#[tokio::test(start_paused = true)]
async fn a_probe_stops_when_its_caller_goes() {
    let speaker = FakeSpeaker::new(vec![pcma()]);
    speaker.set_probe_delay(Duration::from_secs(3600));
    let hub = hub_of(&[("cam", speaker)], limits());
    let stream = hub.get("cam").unwrap();
    let cancel = oxrtc_core::CancellationToken::new();
    let asked = tokio::spawn({
        let (stream, cancel) = (stream.clone(), cancel.clone());
        async move { stream.talk_formats(cancel).await }
    });
    tokio::time::sleep(Duration::from_secs(1)).await;
    cancel.cancel();
    let probes = tokio::time::timeout(Duration::from_secs(1), asked).await.unwrap().unwrap();
    assert_eq!(probes[0].formats, Err(TalkError::Stopped));
}

#[tokio::test(start_paused = true)]
async fn an_input_the_speaker_does_not_take_is_refused_naming_both_without_an_adapter() {
    let speaker = FakeSpeaker::new(vec![pcma()]);
    let hub = hub_of(&[("cam", speaker.clone())], limits());
    let stream = hub.get("cam").unwrap();
    let error = stream.open_talk(TalkWant::live(vec![opus(), pcmu()]), tag()).await.unwrap_err();
    assert_eq!(
        error,
        TalkError::NoFormat {
            speaker: vec!["pcma/8000".into()],
            input: vec!["opus/48000/2".into(), "pcmu/8000".into()]
        }
    );
    assert!(error.to_string().contains("pcma/8000"));
    assert_eq!(hub.talk_lines(), 0);
    assert_eq!(speaker.sessions_started(), 0);
}

#[tokio::test(start_paused = true)]
async fn an_input_in_the_speakers_own_format_passes_through_whatever_the_speakers_order() {
    let speaker = FakeSpeaker::new(vec![opus(), pcmu(), pcma()]);
    let hub = hub_of(&[("cam", speaker.clone())], limits());
    let stream = hub.get("cam").unwrap();
    let handle = stream.open_talk(TalkWant::live(vec![pcma(), pcmu()]), tag()).await.unwrap();
    assert_eq!(handle.speaker_format().name(), "pcmu/8000", "the speaker prefers pcmu to pcma, the input offers both");
    assert_eq!(handle.input_format().name(), "pcmu/8000");
    assert_eq!(speaker.opened_formats().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_playback_with_no_input_format_is_made_in_the_speakers_first() {
    let speaker = FakeSpeaker::new(vec![pcmu(), pcma()]);
    let hub = hub_of(&[("cam", speaker)], limits());
    let handle = hub.get("cam").unwrap().open_talk(TalkWant::playback(), tag()).await.unwrap();
    assert_eq!(handle.speaker_format().name(), "pcmu/8000");
}

/// Turns PCMU into PCMA by flipping every byte, counting what it concealed.
struct Flip {
    queue: VecDeque<TalkFrame>,
    wake: Arc<Notify>,
    pushed: Arc<AtomicUsize>,
}
impl TalkConverter for Flip {
    fn push(&mut self, frame: TalkFrame, _now: Instant) -> Result<(), TalkError> {
        let payload: Vec<u8> = frame.payload.iter().map(|b| !b).collect();
        self.queue.push_back(TalkFrame { payload: Bytes::from(payload), ..frame });
        self.pushed.fetch_add(1, Ordering::SeqCst);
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
        ConverterStats { concealed: 2, late: 1, peak: 1000 }
    }
}
struct FlipAdapter {
    pushed: Arc<AtomicUsize>,
    made: AtomicUsize,
}
impl TalkAdapter for FlipAdapter {
    fn accepts(&self, input: &TalkFormat, speaker: &TalkFormat) -> bool {
        input.codec == Codec::Pcmu && speaker.codec == Codec::Pcma
    }
    fn converter(&self, input: &TalkFormat, speaker: &TalkFormat) -> Result<Box<dyn TalkConverter>, TalkError> {
        if !self.accepts(input, speaker) {
            return Err(TalkError::Unsupported("no".into()));
        }
        self.made.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(Flip { queue: VecDeque::new(), wake: Arc::new(Notify::new()), pushed: self.pushed.clone() }))
    }
}

#[tokio::test(start_paused = true)]
async fn the_adapter_turns_an_input_into_the_speakers_format() {
    let speaker = FakeSpeaker::new(vec![pcma()]);
    let hub = hub_of(&[("cam", speaker.clone())], limits());
    let adapter = Arc::new(FlipAdapter { pushed: Arc::default(), made: AtomicUsize::new(0) });
    assert!(hub.set_talk_adapter(adapter.clone()));
    assert!(!hub.set_talk_adapter(adapter.clone()), "the adapter is set once");
    let stream = hub.get("cam").unwrap();
    let handle = stream.open_talk(live(pcmu()), tag()).await.unwrap();
    assert_eq!(handle.input_format().name(), "pcmu/8000");
    assert_eq!(handle.speaker_format().name(), "pcma/8000");
    handle.send(TalkFrame::new(0, vec![0x0f; 160])).unwrap();
    assert!(eventually(Duration::from_secs(1), || speaker.received().len() == 1).await);
    assert_eq!(speaker.received()[0].payload.as_ref(), &[0xf0; 160][..], "the speaker got the converted sound");
    assert_eq!(adapter.pushed.load(Ordering::SeqCst), 1);
    assert_eq!(handle.stats().converter.concealed, 2);
    let shown = stream.snapshot().consumers[0].talk.clone().unwrap();
    assert_eq!((shown.converter.concealed, shown.converter.late, shown.converter.peak), (2, 1, 1000));
    // An input the adapter cannot turn into the speaker's is still refused.
    let refused = stream.open_talk(live(opus()), tag()).await.unwrap_err();
    assert!(matches!(refused, TalkError::NoFormat { .. }));
}

#[tokio::test(start_paused = true)]
async fn a_line_is_listed_as_a_consumer_of_kind_talk_with_its_origin() {
    let speaker = FakeSpeaker::new(vec![pcma().with_ptime(20)]);
    let hub = hub_of(&[("cam", speaker)], limits());
    let stream = hub.get("cam").unwrap();
    let handle = stream
        .open_talk(
            live(pcma()),
            ConsumerTag::new("webrtc").with_remote("192.0.2.9:5000").with_user_agent("Mozilla/5.0"),
        )
        .await
        .unwrap();
    for frame in frames(&pcma(), 3) {
        handle.send(frame).unwrap();
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    let snapshot = stream.snapshot();
    assert_eq!(snapshot.consumers.len(), 1);
    let consumer = &snapshot.consumers[0];
    assert_eq!(consumer.kind, "talk/webrtc");
    assert_eq!(consumer.remote.as_deref(), Some("192.0.2.9:5000"));
    assert_eq!(consumer.user_agent.as_deref(), Some("Mozilla/5.0"));
    assert_eq!(consumer.frames, 3);
    assert_eq!(consumer.bytes, 480);
    let talk = consumer.talk.as_ref().unwrap();
    assert_eq!((talk.input.as_str(), talk.speaker.as_str()), ("pcma/8000", "pcma/8000"));
    assert_eq!(talk.source, "fake:cam");
    assert_eq!(talk.state, TalkState::Open);
    assert_eq!(talk.packets_out, 3);
    assert_eq!(talk.bytes_out, 480);
    let source = snapshot.sources[0].talk.clone().unwrap();
    assert!(source.line);
    assert_eq!(source.formats, vec!["pcma/8000".to_owned()]);
    drop(handle);
    let after = stream.snapshot();
    assert!(after.consumers.is_empty(), "the line leaves the listing");
    assert!(!after.sources[0].talk.clone().unwrap().line);
}

#[tokio::test(start_paused = true)]
async fn a_tag_already_named_talk_is_not_named_twice_and_a_line_is_no_viewer() {
    let hub = hub_of(&[("cam", FakeSpeaker::new(vec![pcma()]))], Limits { max_consumers_per_stream: 1, ..limits() });
    let stream = hub.get("cam").unwrap();
    let _viewer = stream.subscribe(&oxrtc_core::Want::all(), tag()).await.unwrap();
    let handle = stream.open_talk(live(pcma()), ConsumerTag::new("talk/ws")).await.unwrap();
    let kinds: Vec<String> = stream.snapshot().consumers.into_iter().map(|c| c.kind).collect();
    assert!(kinds.contains(&"talk/ws".to_owned()), "{kinds:?}");
    drop(handle);
}

#[tokio::test(start_paused = true)]
async fn a_newer_line_replaces_the_older_by_default() {
    let speaker = FakeSpeaker::new(vec![pcma()]);
    let hub = hub_of(&[("cam", speaker.clone())], limits());
    let stream = hub.get("cam").unwrap();
    let old = stream.open_talk(live(pcma()), tag()).await.unwrap();
    let new = stream.open_talk(live(pcma()), tag()).await.unwrap();
    assert_eq!(old.ended().await, TalkError::TakenOver);
    assert!(matches!(old.send(frames(&pcma(), 1).remove(0)), Err(TalkSendError::Ended(TalkError::TakenOver))));
    assert_eq!(hub.talk_lines(), 1);
    assert!(
        eventually(Duration::from_secs(1), || stream.snapshot().consumers.len() == 1).await,
        "the replaced line left the listing"
    );
    new.send(frames(&pcma(), 1).remove(0)).unwrap();
    assert!(eventually(Duration::from_secs(1), || speaker.received().len() == 1).await);
    drop(old);
    assert_eq!(hub.talk_lines(), 1, "dropping the replaced handle does not free the newer line's place");
    assert!(new.end_reason().is_none());
}

#[tokio::test(start_paused = true)]
async fn the_refuse_policy_keeps_the_first_line_and_answers_busy() {
    let speaker = FakeSpeaker::new(vec![pcma()]);
    let mut limits = limits();
    limits.talk.takeover = TalkTakeover::Refuse;
    let hub = hub_of(&[("cam", speaker)], limits);
    let stream = hub.get("cam").unwrap();
    let first = stream.open_talk(live(pcma()), tag()).await.unwrap();
    assert!(matches!(stream.open_talk(live(pcma()), tag()).await, Err(TalkError::Busy(_))));
    // A request may ask for the other policy.
    let want = TalkWant { takeover: Some(TalkTakeover::Replace), ..live(pcma()) };
    let second = stream.open_talk(want, tag()).await.unwrap();
    assert_eq!(first.ended().await, TalkError::TakenOver);
    assert!(second.end_reason().is_none());
}

#[tokio::test(start_paused = true)]
async fn lines_in_all_are_bounded_and_a_place_given_back_is_usable_again() {
    let names: Vec<String> = (0..9).map(|i| format!("cam{i}")).collect();
    let speakers: Vec<(&str, Arc<FakeSpeaker>)> =
        names.iter().map(|n| (n.as_str(), FakeSpeaker::new(vec![pcma()]))).collect();
    let hub = hub_of(&speakers, limits());
    let mut handles = Vec::new();
    for name in names.iter().take(8) {
        handles.push(hub.get(name).unwrap().open_talk(live(pcma()), tag()).await.unwrap());
    }
    assert_eq!(hub.talk_lines(), 8);
    let ninth = hub.get("cam8").unwrap().open_talk(live(pcma()), tag()).await;
    assert!(matches!(ninth, Err(TalkError::Limit(_))), "{ninth:?}");
    assert_eq!(hub.talk_lines(), 8);
    // Replacing a line on a speaker already in use takes no further place.
    let again = hub.get("cam0").unwrap().open_talk(live(pcma()), tag()).await.unwrap();
    assert_eq!(hub.talk_lines(), 8);
    drop(again);
    assert_eq!(hub.talk_lines(), 7);
    handles.clear();
    assert_eq!(hub.talk_lines(), 0);
    assert!(hub.get("cam8").unwrap().open_talk(live(pcma()), tag()).await.is_ok());
}

#[tokio::test(start_paused = true)]
async fn talk_turned_off_by_a_zero_limit_says_so() {
    let mut limits = limits();
    limits.talk.max_total = 0;
    let hub = hub_of(&[("cam", FakeSpeaker::new(vec![pcma()]))], limits);
    let error = hub.get("cam").unwrap().open_talk(live(pcma()), tag()).await.unwrap_err();
    assert!(matches!(error, TalkError::Unsupported(_)), "{error:?}");
}

#[tokio::test(start_paused = true)]
async fn a_line_that_goes_quiet_closes_its_speakers_session_and_the_next_frame_opens_it_again() {
    let speaker = FakeSpeaker::new(vec![pcma()]);
    let hub = hub_of(&[("cam", speaker.clone())], limits());
    let stream = hub.get("cam").unwrap();
    let handle = stream.open_talk(live(pcma()), tag()).await.unwrap();
    handle.send(frames(&pcma(), 1).remove(0)).unwrap();
    tokio::time::sleep(Duration::from_secs(19)).await;
    assert_eq!(handle.state(), TalkState::Open);
    assert_eq!(speaker.sessions_open(), 1);
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(handle.state(), TalkState::Idle, "20 s without a frame");
    assert!(
        eventually(Duration::from_secs(1), || speaker.sessions_open() == 0).await,
        "the speaker's session is closed"
    );
    assert!(handle.end_reason().is_none(), "the line itself stays");
    assert_eq!(hub.talk_lines(), 1);
    handle.send(frames(&pcma(), 2).remove(1)).unwrap();
    assert!(
        eventually(Duration::from_secs(2), || speaker.received().len() == 2).await,
        "the frame that woke it is not lost"
    );
    assert_eq!(speaker.sessions_started(), 2);
    assert_eq!(handle.state(), TalkState::Open);
}

#[tokio::test(start_paused = true)]
async fn a_live_line_ends_at_its_duration_and_a_playback_has_its_own() {
    let mut limits = limits();
    limits.talk.max_duration_live = Duration::from_secs(60);
    limits.talk.max_duration_play = Duration::from_secs(120);
    limits.talk.idle_timeout = Duration::from_secs(3600);
    let hub = hub_of(&[("cam", FakeSpeaker::new(vec![pcma()])), ("cam2", FakeSpeaker::new(vec![pcma()]))], limits);
    let live_line = hub.get("cam").unwrap().open_talk(live(pcma()), tag()).await.unwrap();
    let play =
        hub.get("cam2").unwrap().open_talk(TalkWant { kind: TalkKind::Playback, ..live(pcma()) }, tag()).await.unwrap();
    assert!(matches!(live_line.ended().await, TalkError::Limit(_)));
    assert!(play.end_reason().is_none());
    assert_eq!(hub.talk_lines(), 1);
    assert!(matches!(play.ended().await, TalkError::Limit(_)));
    assert!(eventually(Duration::from_secs(1), || hub.talk_lines() == 0).await);
}

#[tokio::test(start_paused = true)]
async fn a_hung_open_is_abandoned_and_a_later_one_goes_through() {
    let speaker = FakeSpeaker::new(vec![pcma()]);
    speaker.hang_next_open();
    let hub = hub_of(&[("cam", speaker.clone())], limits());
    let stream = hub.get("cam").unwrap();
    let start = Instant::now();
    let error = stream.open_talk(live(pcma()), tag()).await.unwrap_err();
    assert_eq!(error, TalkError::TimedOut(Duration::from_secs(10)));
    assert_eq!(start.elapsed(), Duration::from_secs(10));
    assert_eq!(hub.talk_lines(), 0);
    assert!(stream.snapshot().consumers.is_empty());
    assert!(stream.open_talk(live(pcma()), tag()).await.is_ok());
}

#[tokio::test(start_paused = true)]
async fn a_speaker_that_hangs_up_ends_the_line_with_its_reason() {
    let speaker = FakeSpeaker::new(vec![pcma()]);
    let hub = hub_of(&[("cam", speaker.clone())], limits());
    let handle = hub.get("cam").unwrap().open_talk(live(pcma()), tag()).await.unwrap();
    speaker.hang_up();
    let reason = handle.ended().await;
    assert!(matches!(reason, TalkError::Unreachable(_)), "{reason:?}");
    assert!(eventually(Duration::from_secs(1), || hub.talk_lines() == 0).await);
    assert!(handle.send(frames(&pcma(), 1).remove(0)).is_err());
    assert_eq!(handle.state(), TalkState::Ended);
}

#[tokio::test(start_paused = true)]
async fn removing_the_stream_ends_its_lines() {
    let speaker = FakeSpeaker::new(vec![pcma()]);
    let hub = hub_of(&[("cam", speaker.clone())], limits());
    let handle = hub.get("cam").unwrap().open_talk(live(pcma()), tag()).await.unwrap();
    assert!(hub.remove("cam"));
    assert_eq!(handle.ended().await, TalkError::Stopped);
    assert!(eventually(Duration::from_secs(1), || hub.talk_lines() == 0).await);
    assert!(eventually(Duration::from_secs(1), || speaker.sessions_open() == 0).await);
}

#[tokio::test(start_paused = true)]
async fn a_request_may_name_the_source_it_wants_and_one_that_has_no_speaker_is_refused() {
    let (a, b) = (FakeSpeaker::new(vec![pcma()]), FakeSpeaker::new(vec![pcma()]));
    let factory = Arc::new(FakeFactory::default());
    factory.add("video", Script::video(Codec::H264, Script::gop(5)));
    factory.add_talker("a", Script::video(Codec::H264, Script::gop(5)), a);
    factory.add_talker("b", Script::video(Codec::H264, Script::gop(5)), b);
    let hub = hub_with(factory, limits());
    let stream = hub.upsert("s", &["fake:video", "fake:a", "fake:b"]).unwrap();
    let handle = stream.open_talk(TalkWant { source: Some(2), ..live(pcma()) }, tag()).await.unwrap();
    assert_eq!(handle.source(), "fake:b");
    drop(handle);
    assert!(matches!(
        stream.open_talk(TalkWant { source: Some(0), ..live(pcma()) }, tag()).await,
        Err(TalkError::NoSpeaker(_))
    ));
}

#[tokio::test(start_paused = true)]
async fn an_alias_brings_the_speakers_of_the_stream_it_names() {
    let speaker = FakeSpeaker::new(vec![pcma()]);
    let hub = hub_of(&[("cam", speaker.clone())], limits());
    let stream = hub.upsert("front", &["stream:cam"]).unwrap();
    assert_eq!(stream.talkers().len(), 1, "the stream named by the alias");
    let handle = stream.open_talk(live(pcma()), tag()).await.unwrap();
    assert_eq!(handle.source(), "fake:cam");
    // The alias and its target share the speaker: one line at a time.
    let target = hub.get("cam").unwrap();
    let second = target.open_talk(live(pcma()), tag()).await.unwrap();
    assert_eq!(handle.ended().await, TalkError::TakenOver);
    drop(second);
}

#[tokio::test(start_paused = true)]
async fn the_frames_the_line_sends_after_a_stall_lose_the_oldest_and_are_counted() {
    let speaker = FakeSpeaker::new(vec![pcma()]);
    speaker.stall(true);
    let mut limits = limits();
    limits.talk.queue.max_bytes = 8 * 1024;
    limits.talk.queue.max_age = Duration::from_secs(60);
    let hub = hub_of(&[("cam", speaker.clone())], limits);
    let handle = hub.get("cam").unwrap().open_talk(live(pcma()), tag()).await.unwrap();
    for frame in frames(&pcma(), 1000) {
        handle.send(frame).unwrap();
        tokio::task::yield_now().await;
    }
    let stats = handle.stats();
    assert_eq!(stats.input.frames, 1000);
    assert!(stats.input.queued_bytes <= 8 * 1024, "{stats:?}");
    assert!(stats.input.dropped + stats.dropped_out > 0, "{stats:?}");
    speaker.stall(false);
    assert!(
        eventually(Duration::from_secs(5), || speaker.received().last().is_some_and(|f| f.pts == 999 * 160)).await,
        "the newest frame got through"
    );
}

#[tokio::test(start_paused = true)]
async fn a_line_larger_than_the_queue_is_refused_not_queued() {
    let hub = hub_of(&[("cam", FakeSpeaker::new(vec![pcma()]))], limits());
    let handle = hub.get("cam").unwrap().open_talk(live(pcma()), tag()).await.unwrap();
    let huge = TalkFrame::new(0, vec![0; 70 * 1024]);
    assert!(matches!(handle.send(huge), Err(TalkSendError::TooLarge { .. })));
    assert!(matches!(handle.send(TalkFrame::new(0, Vec::new())), Err(TalkSendError::Empty)));
    assert_eq!(handle.stats().input.frames, 0);
}

#[tokio::test(start_paused = true)]
async fn stop_ends_the_line_and_gives_its_place_back() {
    let speaker = FakeSpeaker::new(vec![pcma()]);
    let hub = hub_of(&[("cam", speaker.clone())], limits());
    let handle = hub.get("cam").unwrap().open_talk(live(pcma()), tag()).await.unwrap();
    handle.stop();
    assert_eq!(handle.end_reason(), Some(TalkError::Stopped));
    assert_eq!(hub.talk_lines(), 0);
    assert!(eventually(Duration::from_secs(1), || speaker.sessions_open() == 0).await);
}
