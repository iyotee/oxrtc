//! Data tracks (KLV, other metadata) through want, selection and subscription
//! (F30 CDC4, D234): taken only by a consumer that asks, never gated on a
//! picture's keyframe, bounded by the consumer's queue like any frame.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{FakeFactory, Script, hub_with, limits};
use oxrtc_core::queue::ITEM_OVERHEAD;
use oxrtc_core::{
    Codec, ConsumerTag, Event, Limits, MediaKind, MediaWant, QueueBudget, SubscribeError, Subscription, TrackInfo, Want,
};

/// A picture (a keyframe each 10th) and a data unit, alternating.
fn camera() -> Script {
    Script {
        tracks: vec![TrackInfo::video(Codec::H264), TrackInfo::data(Codec::Klv)],
        frames: (0..400).map(|i| if i % 2 == 0 { (0, i % 20 == 0) } else { (1, false) }).collect(),
        interval: Duration::from_millis(10),
        ..Script::video(Codec::H264, vec![])
    }
}

fn setup(script: Script, limits: Limits) -> (Arc<oxrtc_core::Stream>, Arc<common::Fake>) {
    let factory = Arc::new(FakeFactory::default());
    let fake = factory.add("cam", script);
    let hub = hub_with(factory, limits);
    (hub.upsert("cam", &["fake:cam"]).unwrap(), fake)
}

fn with_data(want: Want) -> Want {
    Want { data: MediaWant::Any, ..want }
}

/// The events of `sub` for `window`.
async fn read_for(sub: &mut Subscription, window: Duration) -> Vec<Event> {
    let mut events = Vec::new();
    let end = tokio::time::Instant::now() + window;
    while let Ok(Ok(event)) = tokio::time::timeout_at(end, sub.recv()).await {
        events.push(event);
    }
    events
}

fn tracks_of(events: &[Event]) -> Vec<(MediaKind, Codec)> {
    match events.iter().find_map(|e| if let Event::Tracks(t) = e { Some(t.clone()) } else { None }) {
        Some(tracks) => tracks.iter().map(|t| (t.kind, t.codec)).collect(),
        None => Vec::new(),
    }
}

fn frames_of(events: &[Event], track: usize) -> Vec<Arc<oxrtc_core::Frame>> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Frame { track: t, frame } if *t == track => Some(frame.clone()),
            _ => None,
        })
        .collect()
}

#[tokio::test(start_paused = true)]
async fn a_data_track_reaches_only_the_consumer_that_asked_for_it() {
    let (stream, _) = setup(camera(), limits());
    let mut plain = stream.subscribe(&Want::all(), ConsumerTag::new("plain")).await.unwrap();
    let mut asked = stream.subscribe(&with_data(Want::all()), ConsumerTag::new("asked")).await.unwrap();
    let mut narrowed =
        stream.subscribe(&Want::from_query("video&data=klv").unwrap(), ConsumerTag::new("narrowed")).await.unwrap();

    let plain = read_for(&mut plain, Duration::from_secs(1)).await;
    assert_eq!(tracks_of(&plain), [(MediaKind::Video, Codec::H264)], "a consumer that does not name data gets none");
    assert!(!frames_of(&plain, 0).is_empty());
    assert!(plain.iter().all(|e| !matches!(e, Event::Frame { track, .. } if *track != 0)));

    let asked = read_for(&mut asked, Duration::from_secs(1)).await;
    assert_eq!(tracks_of(&asked), [(MediaKind::Video, Codec::H264), (MediaKind::Data, Codec::Klv)]);
    let units = frames_of(&asked, 1);
    assert!(units.len() > 20, "units flow: {}", units.len());
    assert!(units.iter().all(|u| u.keyframe), "every unit stands alone");
    assert!(units.windows(2).all(|w| w[0].pts < w[1].pts), "in order, on the track's clock");

    let narrowed = read_for(&mut narrowed, Duration::from_secs(1)).await;
    assert_eq!(tracks_of(&narrowed), tracks_of(&asked), "`?data=klv` names the codec the track has");
    let listing = stream.snapshot();
    assert_eq!(listing.consumers.len(), 3);
}

#[tokio::test(start_paused = true)]
async fn a_codec_the_track_does_not_have_is_not_taken_and_the_picture_goes_on() {
    let (stream, _) = setup(camera(), limits());
    let want = Want { data: MediaWant::OneOf(vec![Codec::PassData]), ..Want::all() };
    let mut sub = stream.subscribe(&want, ConsumerTag::new("other")).await.unwrap();
    let events = read_for(&mut sub, Duration::from_millis(500)).await;
    assert_eq!(tracks_of(&events), [(MediaKind::Video, Codec::H264)]);
}

#[tokio::test(start_paused = true)]
async fn data_alone_is_read_with_no_picture_and_a_stream_without_data_has_nothing_for_it() {
    let (stream, _) = setup(camera(), limits());
    let only = Want { data: MediaWant::Any, ..Want::default() };
    let mut sub = stream.subscribe(&only, ConsumerTag::new("klv")).await.unwrap();
    let events = read_for(&mut sub, Duration::from_secs(1)).await;
    assert_eq!(tracks_of(&events), [(MediaKind::Data, Codec::Klv)]);
    assert!(frames_of(&events, 0).len() > 20, "the units, whatever the picture does");

    let (plain, _) = setup(Script::video(Codec::H264, Script::gop(25)), limits());
    assert!(matches!(
        plain.subscribe(&only, ConsumerTag::new("klv")).await.err(),
        Some(SubscribeError::NoMatchingSource)
    ));
    // Asked beside a picture, the missing data is no failure.
    let mut with_picture = plain.subscribe(&with_data(Want::all()), ConsumerTag::new("both")).await.unwrap();
    let events = read_for(&mut with_picture, Duration::from_millis(500)).await;
    assert_eq!(tracks_of(&events), [(MediaKind::Video, Codec::H264)]);
}

#[tokio::test(start_paused = true)]
async fn a_slot_offers_data_only_when_its_tracks_hold_one() {
    // Declared tracks decide before anything runs: no source is started for a
    // data wish its declaration cannot meet.
    let declared =
        Script { declared: Some(vec![(MediaKind::Video, Codec::H264)]), ..Script::video(Codec::H264, Script::gop(25)) };
    let (stream, fake) = setup(declared, limits());
    let only = Want { data: MediaWant::Any, ..Want::default() };
    assert!(stream.subscribe(&only, ConsumerTag::new("klv")).await.is_err());
    assert_eq!(fake.runs(), 0, "nothing started to look for a data track it does not declare");

    let with =
        Script { declared: Some(vec![(MediaKind::Video, Codec::H264), (MediaKind::Data, Codec::Klv)]), ..camera() };
    let (stream, _) = setup(with, limits());
    let mut sub = stream.subscribe(&only, ConsumerTag::new("klv")).await.unwrap();
    assert_eq!(tracks_of(&read_for(&mut sub, Duration::from_millis(500)).await), [(MediaKind::Data, Codec::Klv)]);
}

#[tokio::test(start_paused = true)]
async fn data_units_survive_a_video_keyframe_drop() {
    // A queue of a few items and a consumer that reads late: the picture is
    // dropped back to a keyframe it never gets (the units pile up behind the
    // deltas), and from then on video waits for one. The data track does
    // not: its units are keyframes of their own.
    let budget = QueueBudget { max_bytes: 8 * (ITEM_OVERHEAD + 16), max_age: Duration::from_secs(600) };
    let script = Script {
        frames: [(0, true)]
            .into_iter()
            .chain((1..80).map(|i| if i % 3 == 0 { (1, false) } else { (0, false) }))
            .collect(),
        ..camera()
    };
    let (stream, _) = setup(script, Limits { live_queue: budget, ..limits() });
    let mut sub = stream.subscribe(&with_data(Want::all()), ConsumerTag::new("slow")).await.unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;
    let events = read_for(&mut sub, Duration::from_millis(200)).await;
    let lost = events.iter().position(|e| matches!(e, Event::Discontinuity)).expect("the picture was cut");
    let after = &events[lost..];
    assert!(
        after.iter().all(|e| !matches!(e, Event::Frame { track: 0, .. })),
        "no delta of the picture is passed on before a keyframe"
    );
    let units = frames_of(after, 1);
    assert!(!units.is_empty(), "the data track goes on while the picture waits for its keyframe");
}

#[tokio::test(start_paused = true)]
async fn a_unit_too_large_ends_nothing_but_the_refusal_is_counted() {
    // The scripted driver stops a run at a refused frame; what is pinned here is
    // the core's own answer and its counter (`Limits::max_data_unit`).
    let script = Script {
        tracks: vec![TrackInfo::video(Codec::H264), TrackInfo::data(Codec::Klv)],
        frames: vec![(0, true), (1, false), (0, false)],
        ..camera()
    };
    let (stream, _) = setup(script, Limits { max_data_unit: 8, ..limits() });
    let mut sub = stream.subscribe(&with_data(Want::all()), ConsumerTag::new("asked")).await.unwrap();
    let events = read_for(&mut sub, Duration::from_secs(1)).await;
    assert!(frames_of(&events, 1).is_empty(), "the 16-byte unit is over the 8-byte bound");
    let listing = stream.snapshot();
    assert!(listing.sources[0].rejected >= 1, "refused and counted: {}", listing.sources[0].rejected);
}
