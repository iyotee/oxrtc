//! The adapter through the core: a microphone's Opus into a camera's speaker
//! of another format, on the core's own fake speaker and virtual time.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::sync::Arc;
use std::time::Duration;

use oxrtc_audio::opus::Encoder;
use oxrtc_core::talk::{TalkAdapter, TalkFormat, TalkFrame, TalkWant};
use oxrtc_core::talk_testing::{FakeSpeaker, SpeakerFactory, SpeakerFixture, eventually};
use oxrtc_core::{Codec, ConsumerTag, Limits};
use oxrtc_talk::AudioAdapter;
use tokio::time::Instant;

fn opus() -> TalkFormat {
    TalkFormat::new(Codec::Opus, 48_000, 2)
}

fn pcma() -> TalkFormat {
    TalkFormat::new(Codec::Pcma, 8000, 1)
}

fn packets(count: usize) -> Vec<TalkFrame> {
    let mut encoder = Encoder::new(48_000).unwrap();
    (0..count)
        .map(|k| {
            let tone: Vec<i16> = (0..960)
                .map(|i| (((k * 960 + i) as f64 / 48.0 * std::f64::consts::TAU).sin() * 8000.0) as i16)
                .collect();
            TalkFrame::new(k as i64 * 960, encoder.encode(&tone).unwrap())
        })
        .collect()
}

#[test]
fn the_adapter_says_what_it_can_turn_into_what() {
    let adapter = AudioAdapter::default();
    for speaker in [pcma(), TalkFormat::new(Codec::Pcmu, 8000, 1), TalkFormat::new(Codec::G722, 8000, 1), opus()] {
        assert!(adapter.accepts(&opus(), &speaker), "{speaker}");
        assert!(adapter.accepts(&pcma(), &speaker), "{speaker}");
    }
    assert!(!adapter.accepts(&opus(), &TalkFormat::new(Codec::Aac, 16_000, 1)));
    assert!(!adapter.accepts(&TalkFormat::new(Codec::H264, 90_000, 1), &pcma()));
    assert!(adapter.converter(&opus(), &TalkFormat::new(Codec::Aac, 16_000, 1)).is_err());
}

#[tokio::test(start_paused = true)]
async fn a_microphone_reaches_a_speaker_of_another_format_through_the_hub() {
    let speaker = FakeSpeaker::new(vec![pcma().with_ptime(20)]);
    let factory = Arc::new(SpeakerFactory::default());
    factory.add("door", speaker.talker());
    let hub = SpeakerFactory::hub(factory, Limits::default());
    assert!(hub.set_talk_adapter(Arc::new(AudioAdapter::default())));
    hub.upsert("door", &["speaker:door".to_owned()]).unwrap();
    let stream = hub.get("door").unwrap();
    let handle = stream.open_talk(TalkWant::live(vec![opus()]), ConsumerTag::new("test")).await.unwrap();
    assert_eq!(handle.input_format().name(), "opus/48000/2");
    assert_eq!(handle.speaker_format().name(), "pcma/8000");
    for frame in packets(50) {
        handle.send(frame).unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        eventually(Duration::from_secs(2), || speaker.received().len() >= 48).await,
        "{}",
        speaker.received().len()
    );
    let received = speaker.received();
    assert!(received.iter().all(|f| f.payload.len() == 160), "20 ms of A-law a packet");
    for pair in received.windows(2) {
        assert_eq!(pair[1].pts - pair[0].pts, 160);
    }
    let shown = stream.snapshot().consumers[0].talk.clone().unwrap();
    assert!(shown.converter.peak > 5000, "the meter saw the tone: {}", shown.converter.peak);
    assert_eq!(shown.converter.concealed, 0);
}

#[tokio::test(start_paused = true)]
async fn next_is_cancel_safe_and_waits_for_sound() {
    let mut converter = AudioAdapter::default().converter(&opus(), &pcma()).unwrap();
    // Nothing pushed: pending, and dropping the future loses nothing.
    assert!(tokio::time::timeout(Duration::from_millis(500), converter.next()).await.is_err());
    let now = Instant::now();
    let frames = packets(3);
    for frame in &frames {
        converter.push(frame.clone(), now).unwrap();
    }
    // The first packets are within the lead: they come at once, then paced.
    let first = tokio::time::timeout(Duration::from_millis(1), converter.next()).await.unwrap().unwrap();
    assert!(first.marker);
    assert_eq!(first.payload.len(), 160);
    // A wait cancelled almost at once, then the same wait again: nothing is lost
    // or repeated, whichever of the two the packet comes out of.
    let mut got = Vec::new();
    if let Ok(Ok(frame)) = tokio::time::timeout(Duration::from_micros(1), converter.next()).await {
        got.push(frame);
    }
    while got.len() < 2 {
        got.push(converter.next().await.unwrap());
    }
    assert_eq!(got.first().unwrap().pts - first.pts, 160);
    assert_eq!(got.get(1).unwrap().pts - first.pts, 320);
    assert!(got.iter().all(|f| !f.marker));
    assert_eq!(converter.stats().concealed, 0);
}
